# Contributing

Bug reports and pull requests are welcome. For a large change, open an issue
first so we can agree on the approach.

## Build and test

See [Build from source](README.md#build-from-source) for the requirements.
Run everything on macOS with APFS:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --release
./build.sh
./test.sh
```

The tests create disposable repositories. Never test changes to consolidation
on a real checkout.

- Add every app string to both languages in `app/Resources`, and command-line
  messages to `src/msg.rs`.
- For interface changes, look at the screens `./test.sh` renders in `target/`.
- After changing a dependency, run `python3 licenses/collect.py`.
- Keep real paths, reports and user data out of commits and issues.

Contributions are licensed under the [MIT License](LICENSE).

## Release

1. Set the version in `Cargo.toml`, `Cargo.lock` and `app/Info.plist`, and
   describe it in `CHANGELOG.md`.
2. Push a tag with the same version, such as `v0.1.0`.

The [release workflow](.github/workflows/release.yml) runs the checks, signs
the app, has Apple notarize it and publishes the release. Start it manually
to try everything except the publishing. It reads these from the
`release` environment of the repository:

| Name | Kind | Content |
| --- | --- | --- |
| `DEVELOPER_ID_P12` | secret | Developer ID Application certificate and key, `.p12` in base64 |
| `DEVELOPER_ID_P12_PASSWORD` | secret | Password of the `.p12` |
| `APPLE_ID` | secret | Apple Account used for notarization |
| `APPLE_APP_PASSWORD` | secret | App-specific password of that account |
| `APPLE_TEAM_ID` | variable | Apple developer team |
