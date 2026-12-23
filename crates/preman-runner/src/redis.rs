//! A `redis-request` (record 138): run the pre-request scripts, find the connection, place the
//! command's tokens, send the one command, then the post-response scripts against its reply.

use std::time::Instant;

use preman_errors::{Exit, PremanError};
use preman_redis::classify::permit;
use preman_redis::{DEFAULT_TIMEOUT_MS, Request, ResolvedUrl, Settings, shown_url};
use preman_scripts::chain::{
    POST_SCRIPT_TYPES, PRE_SCRIPT_TYPES, Protocol, has_script_of, resolve_script_chain,
};
use preman_scripts::sandbox::ScriptResponse;
use preman_workspace::connections::load_connections;
use preman_yaml::Value as Yaml;

use crate::emit::{RequestEvents, timings};
use crate::kafka::{DURATION_TIMING, resolve};
use crate::outcome::{RedisRunOutcome, RunOutcome, RunReport};
use crate::run::SqlWrites;
use crate::runner::{
    Machine, RequestRun, RunOptions, ancestor_scripts, field, persist, request_scripts,
};
use crate::scripts::{ScriptSink, ThrowPolicy};
use crate::sql::{
    AGENT_READS_ONLY, CONNECTION_FIELD, CONNECTION_LABEL, ERROR_STATUS, MS_PER_SECOND,
    MUTATIONS_FIELD, OK_STATUS, RAN_CODE, READ_ONLY_HERE, SETTINGS_FIELD, cancelled, count,
    live_request, statement_failure,
};
use crate::wire::{FailureStage, SentRequest, Status};

const COMMAND_FIELD: &str = "command";
const TIMEOUT_FIELD: &str = "timeoutMs";
const COMMAND_LABEL: &str = "command";
/// What `pm.request.url` shows, as a SQL request shows `sql://<connection>`.
const CONNECTION_URL_SCHEME: &str = "redis://";
/// `pm.request.method`, and the verb the history and the run list show.
const REDIS_METHOD: &str = "REDIS";
const SKIPPED_NOT_RUN: &str = "test scripts skipped: the command did not run";
const TRUNCATED_NOTE: &str = "the reply is larger than the 10 MiB preman keeps, so only its start is here; ask for less of it, with a range or a cursor";

pub(crate) fn run_redis_request(
    machine: &mut Machine,
    options: &RunOptions<'_>,
    run: RequestRun<'_>,
    request: &Yaml,
    events: &RequestEvents,
) -> Result<RunOutcome, PremanError> {
    let RequestRun {
        entry,
        store,
        iteration,
        iteration_count,
        save,
    } = run;
    let authored = |name: &str| {
        field(request, name)
            .and_then(Yaml::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let connection_authored = authored(CONNECTION_FIELD);
    let command_authored = authored(COMMAND_FIELD);

    let request_script_list = request_scripts(request);
    let chain = resolve_script_chain(
        &ancestor_scripts(entry),
        request_script_list.as_deref(),
        Protocol::Redis,
    );
    let sink = ScriptSink::new(
        &chain.scripts,
        &entry.name,
        options,
        iteration,
        iteration_count,
        events,
    );

    // 1. Scripts see the command as authored, as the raw body of a request whose method is
    // `REDIS`; an edit to it is the command that runs.
    let mut live = live_request(
        CONNECTION_URL_SCHEME,
        REDIS_METHOD,
        &connection_authored,
        &command_authored,
    )?;
    sink.run(
        machine,
        store,
        &mut live,
        &PRE_SCRIPT_TYPES,
        None,
        ThrowPolicy::Propagate,
    )?;

    // 2. Find the connection and place the tokens. The text is split into words first, so a
    // variable's value is always one argument, whatever it holds.
    let mut warnings = chain.warnings.clone();
    let command = preman_redis::parse(live.body().raw())?
        .bind(&mut |token| resolve(token, store, COMMAND_LABEL))?;
    let settings_block = field(request, SETTINGS_FIELD);
    let setting = |name: &str| settings_block.and_then(|settings| field(settings, name));
    let allowed = matches!(setting(MUTATIONS_FIELD), Some(Yaml::Bool(true)));
    let read_only_run = options.redis_read_only || options.sql_writes == SqlWrites::Refuse;
    if allowed && read_only_run {
        warnings.push(READ_ONLY_HERE.to_owned());
    }
    let settings = Settings {
        timeout_ms: count(setting(TIMEOUT_FIELD)).unwrap_or(DEFAULT_TIMEOUT_MS),
        mutations_enabled: allowed && !read_only_run,
    };
    let refused = permit(&command, settings.mutations_enabled).is_err();
    let connections = load_connections(&options.workspace.root)?;
    let name = resolve(&connection_authored, store, CONNECTION_LABEL)?;
    let url = ResolvedUrl::read(&connections.redis(&name)?.url, |text| {
        resolve(text, store, CONNECTION_LABEL)
    })?;
    let shown_url = shown_url(&url);
    let shown_command = command.shown();

    // 3. Send it. A command that is refused is announced as well, so the window and the history
    // show which one it was; `run` stops it before a connection opens.
    if let Some(events) = events {
        events.sent(
            format!("{REDIS_METHOD} {name}"),
            SentRequest::Redis {
                connection: name.clone(),
                url: shown_url.clone(),
                command: shown_command.clone(),
            },
        );
    }
    let started = Instant::now();
    let ran = machine.runtime.block_on(preman_redis::run(
        &Request {
            url,
            command,
            settings,
            tls: (*options.tls_certs).clone(),
        },
        cancelled(options.signal.clone()),
    ));
    let duration_ms = ran.as_ref().map_or_else(
        |_| started.elapsed().as_secs_f64() * MS_PER_SECOND,
        |result| result.duration_ms as f64,
    );
    let (result, failure) = match ran {
        Ok(result) => match result.failure() {
            Some(error) => (None, Some(error)),
            None => (Some(result), None),
        },
        Err(error) if error.exit_code == Exit::Cli => return Err(error),
        Err(error) if refused && read_only_run => (
            None,
            Some(error.with_details([AGENT_READS_ONLY.to_owned()])),
        ),
        Err(error) => (None, Some(error)),
    };
    if result.as_ref().is_some_and(|result| result.truncated) {
        warnings.push(TRUNCATED_NOTE.to_owned());
    }
    if let Some(events) = events {
        let head = |status: &str| {
            events.head(
                Status::Name(status.to_owned()),
                Vec::new(),
                timings(DURATION_TIMING, duration_ms),
                false,
            );
        };
        if let Some(result) = &result {
            head(OK_STATUS);
            events.body(|| {
                (
                    serde_json::to_vec(&result.body()).unwrap_or_default(),
                    Some(preman_redis::CONTENT_TYPE.to_owned()),
                )
            });
        }
        if let Some(error) = &failure {
            // The server answered, so the pane shows its status. A write preman refused never
            // reached one, and has none.
            if error.exit_code == Exit::Business && !refused {
                head(ERROR_STATUS);
            }
            let mut shown = statement_failure(error, &entry.file);
            if refused {
                shown.stage = FailureStage::Build;
            }
            events.failure_with(shown);
        }
    }

    // 4. Post-response scripts see the reply as `pm.response.json()`.
    match &result {
        None => {
            if has_script_of(&chain.scripts, &POST_SCRIPT_TYPES) {
                warnings.push(SKIPPED_NOT_RUN.to_owned());
            }
        }
        Some(result) => {
            let response = ScriptResponse::Redis {
                code: RAN_CODE,
                code_name: OK_STATUS.to_owned(),
                message: result.reply.summary(),
                duration_ms: result.duration_ms,
                value: result.value(),
            };
            live.freeze();
            sink.run(
                machine,
                store,
                &mut live,
                &POST_SCRIPT_TYPES,
                Some(&response),
                ThrowPolicy::Record,
            )?;
        }
    }

    // 5. Persist variables the scripts changed.
    let persisted = persist(save, options.environment, store)?;
    let exit_code = match &failure {
        Some(error) => error.exit_code,
        None if sink.failed_tests() > 0 => Exit::Test,
        None => Exit::Ok,
    };
    let collected = sink.collected();
    Ok(RunOutcome::Redis(Box::new(RedisRunOutcome {
        report: RunReport {
            entry: entry.clone(),
            warnings,
            console_lines: collected.console_lines,
            tests: collected.tests,
            side_requests: collected.side_requests,
            saved_vars: persisted.saved_vars,
            saved_to: persisted.saved_to,
            unsaved_vars: persisted.unsaved_vars,
            tls_sources: options.tls_certs.sources.clone(),
            exit_code,
        },
        connection: name,
        url: shown_url,
        command: shown_command,
        result,
        failure,
        duration_ms,
    })))
}
