# Contributing to Wharfterm

Bug reports, ideas and pull requests are welcome.

## Before your first pull request

Wharfterm is licensed under the GNU GPL v3 (or later). To keep the option of
offering Wharfterm under other terms in the future, every contributor must
accept the [Contributor License Agreement](CLA.md) once. You keep the
copyright in your work.

To accept, add this comment to your first pull request:

> I have read the Wharfterm CLA (CLA.md, version 1.0) and I agree to it.

Pull requests without it can't be merged.

## Building and testing

```
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

After changing dependencies, run `scripts/third-party-licenses.py`: it updates
`THIRD-PARTY-LICENSES.txt`, which ships with every package.

CI runs the same checks on every push.
