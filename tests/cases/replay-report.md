# App replay

Build: `/Users/lap16078/.local/share/opencode/worktree/67a3d4226ce749d9d71641ade4b33c897186aa36/redis-requests/target/release/preman`

Passed: 738/741

Fallback rate: not reported by this build

## Distinct differences

| Cases | Id | Where | Kind |
| ---: | --- | --- | --- |
| 3 | `a5209fc3` | `stderr` | text |

## Failing cases

### example-010-migrate

Arguments: `migrate --list`

at stderr, line 1, column 24, char 23: expected "…Postman Desktop ⟨d⟩oes not appear t…", got "…Postman Desktop ⟨i⟩s listening on p…"

stderr:

```diff
- error: Postman Desktop does not appear to be running
+ error: Postman Desktop is listening on port 61010 but its main window was not found
  no page target served from desktop.postman.com
  open Postman Desktop and sign in, then try again
```

### example-011-migrate

Arguments: `migrate --workspace 'Payment Core' --out ./payment-core`

at stderr, line 2, column 24, char 55: expected "…Postman Desktop ⟨d⟩oes not appear t…", got "…Postman Desktop ⟨i⟩s listening on p…"

stderr:

```diff
    connecting            0 reads
- error: Postman Desktop does not appear to be running
+ error: Postman Desktop is listening on port 61010 but its main window was not found
  no page target served from desktop.postman.com
  open Postman Desktop and sign in, then try again
```

### trap-005-migrate

Arguments: `migrate --workspace 'héllo wörld' --out ./payment-core`

at stderr, line 2, column 24, char 55: expected "…Postman Desktop ⟨d⟩oes not appear t…", got "…Postman Desktop ⟨i⟩s listening on p…"

stderr:

```diff
    connecting            0 reads
- error: Postman Desktop does not appear to be running
+ error: Postman Desktop is listening on port 61010 but its main window was not found
  no page target served from desktop.postman.com
  open Postman Desktop and sign in, then try again
```
