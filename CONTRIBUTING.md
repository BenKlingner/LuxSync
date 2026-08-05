# Contributing to LuxSync

Thanks for helping improve LuxSync.

## Scope

This repository is the open-source, local-first core (file-based sync). Please do **not** open PRs that add hosted cloud sync, account systems, billing, or third-party API keys meant for a commercial backend. Those belong in the separate LuxSync Cloud product.

## Developer Certificate of Origin (DCO)

By contributing, you certify the [Developer Certificate of Origin 1.1](https://developercertificate.org/). Sign off commits with:

```bash
git commit -s -m "Your message"
```

That adds a `Signed-off-by:` line affirming you have the right to submit the contribution under the MIT license.

## Development

```bash
cargo build
cargo test
cargo run -- gui
```

Keep changes focused. Match existing style; avoid drive-by refactors.

## Pull requests

- Describe the problem and the fix
- Note any UX or sync-format impact
- Include `Signed-off-by` on commits (`git commit -s`)
