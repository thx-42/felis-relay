# felis-relay

Lets the phone app reach a [Felis](https://github.com/thx-42/felis) running on a Mac or behind a home
router, with nothing to open or configure. Traffic is encrypted end to end: the relay copies bytes it
cannot read.

- **Host your own**: [guide in English](SELF-HOSTING.md) · [guide en français](SELF-HOSTING.fr.md)
- **Check a running one**: `docker run --rm ghcr.io/thx-42/felis-relay check wss://relay.example.com`
- **How it works**: [PROTOCOL.md](PROTOCOL.md) (in French)

No database and no files: everything is in memory, and both ends reconnect by themselves. Written in
Rust, and a submodule of Felis (`apps/relay`).

## Image

GitHub builds `ghcr.io/thx-42/felis-relay` (amd64 and arm64) on every push to `main`, once the tests
pass: `latest` is `main`, and a `v*` tag gets an image of the same name.

## Development

`cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`

## License

[AGPL-3.0](LICENSE)
