# Step 13: Carry actions

The catcher sends application requests; the pitcher releases each one only
after checking its proof and its validity window.

## Who

The catcher, as sender, and the pitcher, as receiver.

## Settings

| Setting | Scope | Used for |
| --- | --- | --- |
| Action id limit (255 bytes) and `portal-action-*` headers | Protocol | Action requests |

## Requirements

- Every request after confirmation carries the stage-5 catcher proof from
  [step 12](12-authorize-and-agree-time.md) and these headers:

  ```text
  portal-action-id
  portal-action-sequence
  portal-action-not-before-ms
  portal-action-expires-ms
  ```

- `ActionValidity::new` rejects an empty action id, an action id longer than
  255 bytes, an action id that violates HTTP header-value constraints, a
  non-32-byte publication nonce, and an expiry earlier than `not-before`.
- An action is valid only when its publication nonce matches the one bound into
  the agreement, its expiry does not exceed the agreement's, and the pitcher's
  clock window is contained by the action's window.
- Before releasing each action, and before the catcher creates a proof or sends
  a request, each side rechecks its credentials and the connection deadline,
  and closes on expiry, deadline, or clock failure.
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

## Source

Not covered by the proposals.
