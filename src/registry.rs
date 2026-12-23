use pnex_flow_core::runtime::nodes::MetaNode;
use pnex_flow_core::runtime::registry::{RegistryBuilder, RegistryHandle};
use std::collections::BTreeMap;

// Type aliases to simplify complex nested types
type NodeEntry<'a> = (&'a str, &'a MetaNode);
type NodeList<'a> = Vec<NodeEntry<'a>>;
type RedNameMap<'a> = BTreeMap<&'a str, NodeList<'a>>;
type ModuleMap<'a> = BTreeMap<&'a str, RedNameMap<'a>>;

/// The registry of the linked node types. The `externalModules.palette.allowList` and
/// `denyList` settings of the `[web]` table keep or drop the modules other than `node-red`, as
/// upstream does when it loads the node modules. The subflow modules of `<userDir>/node_modules`
/// are registered.
pub fn create_registry(config: Option<&config::Config>) -> pnex_flow_core::Result<RegistryHandle> {
    log::info!("Loading node registry...");
    let palette = config
        .and_then(|c| c.get::<serde_json::Value>("web").ok())
        .and_then(|web| web.get("externalModules").and_then(|e| e.get("palette")).cloned())
        .unwrap_or_default();
    let list = |key: &str| -> Option<Vec<String>> {
        palette
            .get(key)
            .and_then(serde_json::Value::as_array)
            .map(|l| l.iter().filter_map(serde_json::Value::as_str).map(str::to_owned).collect())
    };
    let (allow, deny) = (list("allowList"), list("denyList"));
    let mut builder = RegistryBuilder::default().with_palette_lists(allow.as_deref(), deny.as_deref());
    // The subflow modules of `<userDir>/node_modules` (upstream loads the node modules there).
    if let Some(home) = config.and_then(|c| c.get_string("home_dir").ok()) {
        builder = builder.with_subflow_modules_dir(&std::path::Path::new(&home).join("node_modules"));
        #[cfg(feature = "nodes_connectors")]
        {
            builder = builder.with_connectors_dir(&std::path::Path::new(&home).join("connectors"));
        }
    }
    builder.build()
}

pub async fn list_available_nodes() -> anyhow::Result<()> {
    // Create a registry to discover all nodes
    let registry = RegistryBuilder::default().build()?;
    let all_nodes = registry.all();

    println!("Available Node Types in PNeX Flow:");
    println!("==================================");

    // Group nodes by module first, then by red_name
    let mut modules: ModuleMap = BTreeMap::new();

    for (type_name, meta_node) in all_nodes.iter() {
        modules
            .entry(meta_node.module)
            .or_default()
            .entry(meta_node.red_name)
            .or_default()
            .push((type_name, meta_node));
    }

    for (module, red_names) in modules.iter() {
        println!("\nModule: `{module}`\n");

        for (red_name, nodes) in red_names.iter() {
            // Sort nodes by type_name within each group
            let mut sorted_nodes = nodes.clone();
            sorted_nodes.sort_by_key(|(type_name, _)| *type_name);

            println!("{red_name}:");

            for (_, meta_node) in sorted_nodes {
                // Build flags string
                let mut flags = Vec::new();
                if meta_node.local {
                    flags.push("local");
                }
                if meta_node.user {
                    flags.push("user");
                }
                let flags_str = if flags.is_empty() { String::new() } else { format!("[{}]", flags.join(", ")) };

                println!(
                    "\t{:<26} {}/{}\t\t{} {}",
                    meta_node.red_name, meta_node.module, meta_node.type_, meta_node.version, flags_str
                );
            }
        }
    }

    println!("\nTotal: {} node types available", all_nodes.len());

    Ok(())
}
