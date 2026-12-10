mod block;
mod generate;
mod schema;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let output = PathBuf::from(args.next().context("usage: musb-gen <output-dir>")?);
    ensure!(args.next().is_none(), "usage: musb-gen <output-dir>");

    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data");
    let mut profile_paths = fs::read_dir(data.join("profiles"))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    profile_paths.retain(|path| path.extension().is_some_and(|ext| ext == "yaml"));
    profile_paths.sort();
    ensure!(
        !profile_paths.is_empty(),
        "no profiles in {}",
        data.display()
    );

    let stage = tempfile::tempdir()?;
    let mut profiles = Vec::with_capacity(profile_paths.len());
    for path in profile_paths {
        let staged = stage.path().join(path.file_stem().unwrap());
        let profile = generate::profile(&data, &path, &staged)
            .with_context(|| format!("generating {}", path.display()))?;
        profiles.push(profile);
    }
    let table = stage.path().join("profiles.rs");
    generate::profile_table(&profiles, &table)?;

    for profile in &profiles {
        let name = &profile.name;
        let destination = output.join(name);
        fs::create_dir_all(&destination)
            .with_context(|| format!("creating {}", destination.display()))?;
        for file in ["regs.rs", "info.rs"] {
            fs::copy(stage.path().join(name).join(file), destination.join(file))
                .with_context(|| format!("writing {}", destination.join(file).display()))?;
        }
    }
    fs::copy(table, output.join("profiles.rs")).context("writing profile table")?;
    remove_obsolete_profiles(&output, &profiles)
        .with_context(|| format!("cleaning up obsolete profiles in {}", output.display()))?;
    Ok(())
}

fn remove_obsolete_profiles(output: &Path, profiles: &[schema::Profile]) -> Result<()> {
    let output = output.canonicalize()?;
    for entry in fs::read_dir(&output)? {
        let entry = entry?;
        let name = entry.file_name();
        if !entry.file_type()?.is_dir()
            || profiles.iter().any(|profile| name == profile.name.as_str())
        {
            continue;
        }

        let directory = entry.path();
        if directory.canonicalize()? != directory {
            continue;
        }
        let mut files = fs::read_dir(&directory)?.collect::<std::io::Result<Vec<_>>>()?;
        files.sort_by_key(|file| file.file_name());
        let [info, regs] = files.as_slice() else {
            continue;
        };
        if info.file_name() != "info.rs"
            || regs.file_name() != "regs.rs"
            || !info.file_type()?.is_file()
            || !regs.file_type()?.is_file()
        {
            continue;
        }

        let source = fs::read(info.path())?;
        if String::from_utf8_lossy(&source).lines().next() != Some(generate::GENERATED_HEADER) {
            continue;
        }

        fs::remove_file(regs.path())?;
        fs::remove_file(info.path())?;
        fs::remove_dir(directory)?;
    }
    Ok(())
}
