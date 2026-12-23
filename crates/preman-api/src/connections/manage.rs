//! Connections as a command line and an agent manage them (record 137): given field by field,
//! shown with their passwords masked. Nothing here knows a kind.

use preman_connection::{ConnectionFields, ConnectionSpec};
use preman_errors::PremanError;
use preman_workspace::connections::{Connection, change_connection, load_connections};
use serde::Serialize;

use super::{ConnectionUse, VariableSource, check_written, delete, places, read, save, used_by};

/// One connection as it may be shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionView {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// As written, its passwords masked.
    pub spec: ConnectionSpec,
    /// Where it points once the environment's values are in; absent while a variable is missing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    pub missing: Vec<String>,
    /// Where each `{{variable}}` in it takes its value.
    pub variables: Vec<VariableSource>,
    pub used_by: Vec<ConnectionUse>,
}

/// A connection whose name is gone, and the requests that still name it: they are not rewritten.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NameGone {
    pub name: String,
    /// Its new name; absent when it was deleted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub renamed_to: Option<String>,
    pub still_named_by: Vec<ConnectionUse>,
}

pub fn describe(
    root: &str,
    name: &str,
    environment: Option<&str>,
) -> Result<ConnectionView, PremanError> {
    let detail = read(root, name, environment)?;
    let place = places(root, environment)?
        .into_iter()
        .find(|place| place.name == detail.name);
    let (place, missing) = place.map_or((None, Vec::new()), |found| (found.place, found.missing));
    Ok(ConnectionView {
        used_by: used_by(root, &detail.name, environment)?,
        name: detail.name,
        label: detail.label,
        spec: detail.spec.masked(),
        place,
        missing,
        variables: detail.variables,
    })
}

/// Saves a new connection.
pub fn add(
    root: &str,
    name: &str,
    fields: &ConnectionFields,
    label: Option<&str>,
) -> Result<(), PremanError> {
    save(root, None, name, &fields.apply(None)?, label)
}

/// Changes the fields given and keeps the rest; an empty label drops it.
pub fn edit(
    root: &str,
    name: &str,
    fields: &ConnectionFields,
    label: Option<&str>,
) -> Result<(), PremanError> {
    change_connection(root, name, |saved| {
        let spec = fields.apply(Some(&saved.spec))?;
        check_written(&spec, Some(&saved.spec))?;
        if fields.is_empty() && label.is_none() {
            return Err(PremanError::new(format!(
                "nothing to change on the connection \"{name}\""
            ))
            .with_details(["give the fields to change, or a label"]));
        }
        Ok(Connection {
            name: saved.name.clone(),
            label: label
                .map(|label| label.trim().to_owned())
                .or_else(|| saved.label.clone()),
            spec,
        })
    })
}

pub fn rename(
    root: &str,
    name: &str,
    renamed: &str,
    environment: Option<&str>,
) -> Result<NameGone, PremanError> {
    load_connections(root)?.named(name)?;
    let still_named_by = used_by(root, name, environment)?;
    change_connection(root, name, |saved| {
        Ok(Connection {
            name: renamed.to_owned(),
            ..saved.clone()
        })
    })?;
    Ok(NameGone {
        name: name.to_owned(),
        renamed_to: Some(renamed.trim().to_owned()),
        still_named_by,
    })
}

pub fn remove(root: &str, name: &str, environment: Option<&str>) -> Result<NameGone, PremanError> {
    let still_named_by = used_by(root, name, environment)?;
    delete(root, name)?;
    Ok(NameGone {
        name: name.to_owned(),
        renamed_to: None,
        still_named_by,
    })
}
