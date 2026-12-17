//! @ref LLP 0019.003#6-source-loader — installed package resolution for
//! static graphs, runtime lookups and the standalone builder.
use crate::capabilities::resolver::Resolver;
use oxc_resolver::{ModuleType, Resolution, ResolveError, ResolveOptions};
use std::{fs, path::Path};

pub(crate) fn build_resolvers(source: bool) -> (Resolver, Resolver) {
    resolvers_with_conditions(source, source, None, &[], true, false)
}

pub(crate) fn resolvers_with_conditions(
    source: bool,
    module_sync: bool,
    conditions: Option<Vec<String>>,
    extra: &[String],
    typescript: bool,
    preserve_symlinks: bool,
) -> (Resolver, Resolver) {
    let mut extensions: Vec<String> = vec![
        ".ts".into(),
        ".tsx".into(),
        ".mts".into(),
        ".js".into(),
        ".mjs".into(),
        ".cjs".into(),
        ".jsx".into(),
        ".json".into(),
    ];
    let mut extension_alias: Vec<(String, Vec<String>)> = vec![
        (
            ".js".into(),
            vec![".ts".into(), ".tsx".into(), ".js".into()],
        ),
        (".jsx".into(), vec![".tsx".into(), ".jsx".into()]),
        (".mjs".into(), vec![".mts".into(), ".mjs".into()]),
        (".cjs".into(), vec![".cts".into(), ".cjs".into()]),
    ];

    if !typescript {
        extensions.retain(|ext| !matches!(ext.as_str(), ".ts" | ".tsx" | ".mts"));
        extension_alias.clear();
    }

    // @ref LLP 0019.003#6-source-loader — use the same condition for
    // precompiled edges, inline expressions and discovered graphs.
    let mut import = vec!["node".into(), "import".into(), "default".into()];
    let mut require = vec!["node".into(), "require".into(), "default".into()];
    // @ref LLP 0019.003#6-source-loader — the source host and its hooks
    // use Node conditions. Only the closed builder prefers bundler entries.
    let mut import_fields = vec!["main".into()];
    let mut require_fields = import_fields.clone();
    if source {
        import.push("node-addons".into());
        require.push("node-addons".into());
        // @ref LLP 0019.003#6-source-loader — an emitted JS file and the
        // TypeScript source referenced by its map often live side by side.
        // Prefer the explicit extension, keeping TS as a fallback.
        for (_, choices) in &mut extension_alias {
            choices.rotate_right(1);
        }
    } else {
        import.push("module".into());
        import_fields.insert(0, "module".into());
        require_fields.push("module".into());
    }
    if module_sync {
        import.push("module-sync".into());
        require.push("module-sync".into());
    }
    if let Some(names) = conditions {
        import = names.clone();
        require = names;
    } else {
        import.extend_from_slice(extra);
        require.extend_from_slice(extra);
    }
    let esm = Resolver::new(ResolveOptions {
        // @ref LLP 0019.003#6-source-loader — NODE_PATH is CommonJS-only.
        node_path: false,
        condition_names: import,
        main_fields: import_fields,
        extensions: extensions.clone(),
        extension_alias: extension_alias.clone(),
        symlinks: !preserve_symlinks,
        module_type: true,
        ..ResolveOptions::default()
    });

    // @ref LLP 0019.003#6-source-loader — .cjs/.mjs are explicit
    // formats, never implicit alternatives for a missing file or index.
    if source {
        extensions.retain(|ext| !matches!(ext.as_str(), ".mjs" | ".cjs" | ".mts"));
    }
    extensions.push(".node".into());
    let cjs = Resolver::new(ResolveOptions {
        // The live loader supplies the current search roots, even after
        // Module._initPaths(). Only the builder needs the startup list.
        node_path: !source && !crate::capabilities::restricted(),
        condition_names: require,
        main_fields: require_fields,
        extensions,
        extension_alias,
        symlinks: !preserve_symlinks,
        module_type: true,
        ..ResolveOptions::default()
    });

    (esm, cjs)
}

// @ref LLP 0019.003#6-source-loader — a dependency without package.json
// cannot inherit the enclosing application's "type" across node_modules.
pub(crate) fn package_type(found: &oxc_resolver::Resolution) -> Option<ModuleType> {
    let kind = found.module_type()?;
    if found.path().extension().is_some_and(|ext| ext == "js")
        && let Some(dir) = found
            .path()
            .ancestors()
            .find(|p| p.ends_with("node_modules"))
        && found
            .package_json()
            .is_none_or(|pkg| !pkg.path().starts_with(dir))
    {
        return None;
    }
    Some(kind)
}

// Only package roots, including @scope/name. Missing paths and package
// subpaths remain build errors even when a catch clause surrounds the call.
pub(super) fn is_package_root(spec: &str) -> bool {
    let component = |s: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    match spec.strip_prefix('@') {
        Some(scoped) => scoped
            .split_once('/')
            .is_some_and(|(scope, name)| component(scope) && component(name)),
        None => component(spec),
    }
}

// Oxc treats a leading slash in "main" as package-relative. Check for
// an absolute main on a miss or before accepting a fallback index file.
// Keep exports errors and the common case of a resolved entry untouched.
pub(crate) fn resolve_node(
    resolver: &Resolver,
    dir: &Path,
    spec: &str,
) -> Result<Resolution, ResolveError> {
    let result = resolver.resolve(dir, spec);
    if !is_package_root(spec) {
        return result;
    }
    let root;
    let package = match &result {
        Ok(file) if file.path().file_stem().is_some_and(|s| s == "index") => file
            .package_json()
            .filter(|p| file.path().parent() == Some(p.directory())),
        Err(ResolveError::NotFound(_)) => {
            let mut options = resolver.options().clone();
            options.resolve_to_context = true;
            let Ok(found) = resolver.clone_with_options(options).resolve(dir, spec) else {
                return result;
            };
            root = found;
            root.package_json().filter(|p| p.directory() == root.path())
        }
        _ => return result,
    };
    if !crate::capabilities::restricted()
        && let Some(pkg) = package
        && pkg.exports().is_none()
        && let Ok(bytes) = fs::read(pkg.path())
        && let Ok(json) = serde_json::from_slice::<serde_json::Value>(&bytes)
        && let Some(main) = json["main"].as_str()
        && Path::new(main).is_absolute()
        && let Ok(entry) = resolver.resolve(pkg.directory(), main)
    {
        return Ok(entry);
    }
    result
}
