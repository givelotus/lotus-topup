# Lotus Rust SDK subset

The MIT-licensed `lotus-core` and `lotus-rpc` crates are copied from `sdk/rust` in givelotus/lotus commit `96925400b514eea6f376e98d7e232aebf595779a`. The workspace manifest omits unrelated crate members. The source and crate manifests are unchanged.

The checkout ships these crates so a public Docker build does not have to initialize unrelated, SSH-only daemon submodules. [Pinned upstream source](https://github.com/givelotus/lotus/tree/96925400b514eea6f376e98d7e232aebf595779a/sdk/rust)
