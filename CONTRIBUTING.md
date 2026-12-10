# Contributing to speedoflie

Bug reports, fixes, tests and documentation are welcome.

## Pull requests

* one topic per pull request, branched from `main`
* the CI checks pass locally: `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test --all`
* tests for new behaviour and for bugs you fix
* never commit credentials, tokens or real customer data, not even in examples or tests

## Licensing of contributions

speedoflie is dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE),
at the user's option. By sending a contribution (a pull request, patch, code,
tests, documentation or data) you confirm that:

1. You wrote it yourself, or you otherwise have the right to submit it, and it
   does not include code copied from projects whose licence is incompatible
   with MIT and Apache-2.0 (for example GPL or AGPL code, or code without a
   licence).
2. You release it under the same dual licence, MIT or Apache-2.0, like the rest
   of speedoflie.

You keep the copyright on your contribution.

## Reporting bugs

Open an issue at <https://github.com/juaquicar/speedoflie/issues> with the steps to
reproduce, what you expected and what happened. Security problems should not go
in public issues: write to the maintainer instead.
