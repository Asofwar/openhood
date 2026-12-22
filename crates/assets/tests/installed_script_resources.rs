//! What the scripts can load: every copy in the game, the mods and the store.

use std::{env, path::PathBuf};

use anyhow::{ensure, Context, Result};
use oh_formats::{
    save_native::sacs::{parse_graph_definitions, GRAPH_TYPE},
    types,
};
use oh_vfs::{GameInstall, Vfs};

/// No installed graph and no document needs the answers that are not known:
/// a graph that is not understood, and a damaged document with a DOCTYPE.
/// Prints only keys and counts.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_USER_DIR"]
fn every_installed_graph_is_read_and_no_document_has_a_doctype() -> Result<()> {
    let path = |name| env::var_os(name).map(PathBuf::from).context(name);
    let install = GameInstall::discover(&path("OPENHOOD_GAME_DIR")?)?
        .with_user_content(&path("OPENHOOD_USER_DIR")?)?;
    let scratch = tempfile::tempdir()?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &scratch.path().join("index"))?;

    let (mut graphs, mut states, mut unread, mut removed, mut failed) = (0, 0, 0, 0, 0);
    vfs.visit_physical_type(GRAPH_TYPE, |priority, key, bytes| {
        let bytes = match bytes {
            Ok(bytes) => bytes,
            Err(error) => {
                println!("NO STREAM {key} at {priority}: {error:#}");
                removed += 1;
                return;
            }
        };
        match parse_graph_definitions(&bytes) {
            Ok(graph) => {
                graphs += 1;
                states += graph.states.len();
                unread += graph.states.len() - graph.transitions.len();
            }
            Err(error) => {
                println!("GRAPH {key} at {priority}: {error:#}");
                failed += 1;
            }
        }
    })?;
    let (mut documents, mut doctypes) = (0, 0);
    vfs.visit_physical_type(types::XML, |priority, key, bytes| {
        let Ok(bytes) = bytes else { return };
        documents += 1;
        if bytes.windows(9).any(|part| part == b"<!DOCTYPE") {
            println!("DOCTYPE {key} at {priority}");
            doctypes += 1;
        }
    })?;
    println!(
        "GRAPHS read {graphs}, failed {failed}, without a stream {removed}; states {states}, unread {unread}"
    );
    println!("DOCUMENTS {documents}, with a DOCTYPE {doctypes}");
    ensure!(graphs > 0 && documents > 0, "nothing is installed");
    ensure!(
        failed == 0 && doctypes == 0,
        "an installed file has no known answer"
    );
    Ok(())
}
