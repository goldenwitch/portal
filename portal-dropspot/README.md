# portal-dropspot

`portal-dropspot` serves Dropspots by the write contract of
[Step 6](../spec/steps/06-write-and-store.md) and the read contract of
[Step 7](../spec/steps/07-poll.md).

```sh
# Serve indices of a minted community at their listed hosts and well_known_port.
portal-dropspot --community communities/loopback.community --index 0 --index 1

# Or serve one Dropspot anywhere, with explicit settings.
portal-dropspot --bind 0.0.0.0:443 --slots 16 --slot-size 65536
```

Every Dropspot of a community must use the community's settings; `--community`
reads them from the minted files.
