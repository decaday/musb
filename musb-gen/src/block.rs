use std::collections::HashMap;
use std::fs;
use std::path::Path;

use anyhow::{ensure, Context, Result};
use serde_yaml::Value;

use crate::schema::Block;

pub fn load(directory: &Path, name: &str) -> Result<Block> {
    load_block(directory, name, &mut Vec::new())
}

fn load_block(directory: &Path, name: &str, parents: &mut Vec<String>) -> Result<Block> {
    ensure!(
        !parents.iter().any(|parent| parent == name),
        "block inheritance cycle: {} -> {name}",
        parents.join(" -> "),
    );
    let path = directory.join(format!("{name}.yaml"));
    let source =
        fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let mut blocks: HashMap<String, Block> =
        serde_yaml::from_str(&source).with_context(|| format!("parsing {}", path.display()))?;
    let mut block = blocks
        .remove("block/USB")
        .with_context(|| format!("missing block/USB in {}", path.display()))?;

    if let Some(parent) = block.inherits.take() {
        parents.push(name.to_owned());
        let parent = load_block(directory, &parent, parents)?;
        parents.pop();

        let mut items = parent.items;
        let parent_indices: HashMap<_, _> = items
            .iter()
            .enumerate()
            .map(|(index, item)| (item.name.clone(), index))
            .collect();
        for item in block.items {
            if let Some(&index) = parent_indices.get(&item.name) {
                items[index] = item;
            } else {
                items.push(item);
            }
        }
        block.items = items;
        block.description = block.description.or(parent.description);
    }
    Ok(block)
}

pub fn to_yaml(block: &Block) -> Result<String> {
    let mut value = serde_yaml::to_value(block)?;
    if let Some(items) = value["items"].as_sequence_mut() {
        for item in items {
            for key in ["bit_size", "byte_offset"] {
                let Some(text) = item[key].as_str() else {
                    continue;
                };
                // Keep symbolic values as strings until the profile supplies their values.
                let number = match text.strip_prefix("0x") {
                    Some(hex) => u64::from_str_radix(hex, 16),
                    None => text.parse(),
                };
                if let Ok(number) = number {
                    item[key] = Value::Number(number.into());
                }
            }
        }
    }
    Ok(serde_yaml::to_string(&HashMap::from([(
        "block/USB",
        value,
    )]))?)
}
