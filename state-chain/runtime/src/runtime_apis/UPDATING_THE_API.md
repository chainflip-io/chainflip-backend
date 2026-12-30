
# READ THIS BEFORE UPDATING THE API TRAITS

Versioning of runtime apis is explained in the [sp-api docs](https://docs.rs/sp-api/latest/sp_api/macro.decl_runtime_apis.html).

Of course it doesn't explain everything, e.g. there's a very useful
`#[renamed($OLD_NAME, $VERSION)]` attribute which will handle renaming
of apis automatically.

If in doubt, look at the implementation of the `decl_api` macro.

## Module hierarchy

Separate API 'namespaces' are grouped into modules. Each module is structured like this:

```code
|- runtime_apis
   |- impl_api     // The impl_api block for all runtime APIs
   |- types        // define / re-export api-level types
   |- *_api        // api interface declaration
      |- types.    // API-local type definitions
```

## Versions

The `api_version` of every custom runtime API equals the runtime's `spec_version`, and is bumped together with it. The
`runtime_api_versions_match_spec_version` test checks this. The macro only accepts integer literals, so the attribute can't
refer to the constant.

Versions up to 22 of `CustomRuntimeApi` predate this convention. They describe released runtimes and must not be renumbered.

Below, `$VERSION` is the `spec_version` of the release that the change will ship in, for example `#[changed_in(20400)]`.
A method needs at most one entry per release: if it already has one for `$VERSION`, the old signature is already recorded.

## When changing an existing method

- Annotate the old method with `#[changed_in($VERSION)]`.
- Handle the old method in the custom rpc implementation using `runtime_api().api_version()`.

## When adding a new method

- Create a dummy method with the same name, but no args and no return value.
- Annotate the dummy method with `#[changed_in($VERSION)]`.
- Handle the dummy method gracefully in the custom rpc implementation using `runtime_api().api_version()`.
