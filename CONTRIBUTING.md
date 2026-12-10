# Contributing to speedoflie

Bug reports, fixes, new measurement back-ends, tests and documentation are
welcome. Contributions are accepted under the terms in
[Licensing of contributions](#licensing-of-contributions), so please read that
section before you send one.

## Pull requests

* one topic per pull request, branched from `main`
* the CI checks pass locally: `cargo fmt --all -- --check`,
  `cargo clippy --all-targets -- -D warnings` and `cargo test --all`
* tests for new behaviour and for bugs you fix
* if you change a physical constant, a propagation model or a delay bound, say
  where the value comes from
* never commit credentials, API keys, tokens or real customer data, not even in
  examples or tests

## Why speedoflie is AGPL

speedoflie is licensed under the
[GNU Affero General Public License v3.0 or later](LICENSE) on purpose.

IP geolocation is mostly sold as an online API. Under a permissive licence
(MIT, Apache) or even the plain GPL, anyone could take this engine, improve it
and sell it as a closed geolocation service without giving anything back,
because running software on a server is not "distributing" it. The AGPL closes
that gap. In practice:

* **you can** use speedoflie for free, for any purpose, including commercial
  work such as audits, investigations or checking where your providers really
  are;
* **you can** study it, change it and run your changes internally;
* **you can** redistribute it or offer it as a service, **as long as** you
  publish the complete source of your version under AGPL-3.0-or-later;
* **you cannot** turn it, or a modified version, into a closed product or
  closed online service.

If the AGPL does not fit your use (for example, you want to build speedoflie
into a proprietary product or a closed geolocation API), you can buy a
**commercial licence** from the copyright holder, Juan Manuel Quijada: contact
him through [GitHub](https://github.com/juaquicar).

## Licensing of contributions

Juan Manuel Quijada holds the copyright on speedoflie. It is dual-licensed:
AGPL for everyone, and a commercial licence for those who cannot work under the
AGPL. So that he can keep offering both, contributions are accepted only on
these terms. By sending a contribution (a pull request, patch, code, tests,
documentation or data) you confirm that:

1. You wrote it yourself, or you otherwise have the right to submit it under
   these terms, and it does not include code you are not allowed to share.
2. You release it to everyone under AGPL-3.0-or-later, like the rest of
   speedoflie.
3. You also grant Juan Manuel Quijada a perpetual, worldwide, non-exclusive,
   royalty-free and irrevocable licence to use, copy, modify, sublicense and
   distribute your contribution under any other licence, open source or
   commercial. This lets him offer speedoflie under other terms without asking
   every contributor again; the public version stays AGPL.
4. You keep the copyright on your contribution and may use it in any way you
   like.

If you do not agree with these terms, please do not send the contribution.

## Reporting bugs

Open an issue at <https://github.com/juaquicar/speedoflie/issues> with the
target, the vantage points you used, what you expected and what happened.
Security problems should not go in public issues: write to the maintainer
instead.
