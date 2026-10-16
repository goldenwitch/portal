# Step 13: Carry actions

The catcher sends application requests; the pitcher releases each one only
after checking its proof and its validity window.

## Who

The catcher, as sender, and the pitcher, as receiver.

## Settings

| Setting | Used for |
| --- | --- |
| Action id limit (255 bytes) and `portal-action-*` headers | Action requests |

## Requirements

- Every request after the time exchange of [step 12](12-agree-time.md)
  carries these headers:

  ```text
  portal-action-id
  portal-action-sequence
  portal-action-not-before-ms
  portal-action-expires-ms
  ```

- `ActionValidity::new` rejects an empty action id, an action id longer than
  255 bytes, an action id that violates HTTP header-value constraints, and an
  expiry earlier than `not-before`.
- An action is valid only when its expiry does not exceed the agreement's
  `valid_until`, and the pitcher's shared-time window is contained by the
  action's window.
- Before releasing each action, and before the catcher sends a request, each
  side rechecks its shared time against `valid_until`, and closes once it is
  reached or on clock failure.
- The tunnel owns connection binding; the application owns execution
  multiplicity. The tunnel releases each verified request once and keeps no
  seen-id or sequence history. `portal-action-sequence` is an opaque
  application value with no ordering requirement.

**Streams**

`PortalClientSession::send_request` opens an HTTP/3 request stream.
`PortalServerSession::next_request` accepts the next request, verifies it, and
returns its request, stream, and validated action. `finish_server_stream`
treats a normal local finish and a remote `H3_NO_ERROR` termination as
success.

## Hands on

Released requests to the application, until [step 14](14-retire-and-close.md).
