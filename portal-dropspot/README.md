# portal-dropspot

A Dropspot: credential-free opaque storage that serves the write contract of
[Step 6](../spec/steps/06-write-and-store.md) and the read contract of
[Step 7](../spec/steps/07-poll.md) over HTTP/3 on QUIC, with TLS 1.3, ALPN `h3`,
and a fresh self-signed certificate that no caller verifies.

- `POST` of exactly one slot to `write_path` replaces a slot chosen uniformly from
  secure entropy and answers `204 No Content`; a shorter body gets
  `400 Bad Request` and a longer one `413 Content Too Large`.
- `GET` of `read_path` answers `200 OK` with every slot in slot order.
- Every other request gets `405 Method Not Allowed`.

Slots start as secure random bytes. A Dropspot authenticates, decrypts,
validates, and logs nothing, and prints nothing while it serves.

```sh
# Serve indices of a minted community at their listed hosts and well_known_port.
portal-dropspot --community communities/loopback.community --index 0 --index 1

# Or serve one Dropspot anywhere, with explicit settings.
portal-dropspot --bind 0.0.0.0:443 --slots 16 --slot-size 65536
```

Every Dropspot of a community must use the community's settings; `--community`
reads them from the minted files.
