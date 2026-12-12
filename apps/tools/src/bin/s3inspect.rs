//! Command-line inspector for DBPF packages.

use std::{
    fs,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use clap::{Parser, Subcommand};
use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use oh_dbpf::{IndexEntry, Package, Tgi};
use oh_formats::{stbl, texture, types};
use oh_vfs::{GameInstall, Vfs};

#[path = "s3inspect/assemblies.rs"]
mod assemblies;
#[path = "s3inspect/audio_formats.rs"]
mod audio_formats;
#[path = "s3inspect/bcl_compat.rs"]
mod bcl_compat;
#[path = "s3inspect/cas_parts.rs"]
mod cas_parts;
#[path = "s3inspect/cas_presets.rs"]
mod cas_presets;
#[path = "s3inspect/lot_links.rs"]
mod lot_links;
#[path = "s3inspect/motion_formats.rs"]
mod motion_formats;
#[path = "s3inspect/native_api.rs"]
mod native_api;
#[path = "s3inspect/native_stubs.rs"]
mod native_stubs;
#[path = "s3inspect/objects.rs"]
mod objects;
#[path = "s3inspect/profile_summary.rs"]
mod profile_summary;
#[path = "s3inspect/stats.rs"]
mod stats;
#[path = "s3inspect/strings.rs"]
mod strings;
#[path = "s3inspect/task_probe.rs"]
mod task_probe;
#[path = "s3inspect/trace_stats.rs"]
mod trace_stats;

#[derive(Parser)]
#[command(about = "Inspect and extract DBPF packages")]
#[command(after_help = "Extracted files contain game data. Keep them out of the repository.")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List the resource keys, sizes, and compression flags in a package.
    List {
        package: PathBuf,
        #[arg(long = "type", value_name = "HEX", value_parser = parse_type)]
        type_id: Option<u32>,
        #[arg(long)]
        json: bool,
    },
    /// Write a single resource identified by its hexadecimal TGI.
    Extract {
        package: PathBuf,
        #[arg(value_parser = parse_tgi)]
        tgi: Tgi,
        #[arg(short, long)]
        output: PathBuf,
    },
    /// Write the selected resources to a directory, naming each file by its TGI.
    ExtractAll {
        package: PathBuf,
        #[arg(short, long)]
        output: PathBuf,
        #[arg(long = "type", value_name = "HEX", value_parser = parse_type)]
        type_id: Option<u32>,
    },
    /// Summarize one package or recursively scan a directory of packages.
    Stats { path: PathBuf },
    /// Report native call frequencies and the first calls in a JSONL trace.
    TraceStats {
        path: PathBuf,
        /// Maximum number of initial calls to display.
        #[arg(long, default_value_t = 20)]
        first: usize,
    },
    /// Summarize a Mono snapshot and a Tracy aggregate export as Markdown.
    ProfileSummary {
        #[arg(long)]
        mono: PathBuf,
        /// Default CPU aggregate output from tracy-csvexport --sep '|'.
        #[arg(long)]
        tracy: PathBuf,
        /// Optional CPU interval output from tracy-csvexport --unwrap --sep '|'.
        #[arg(long)]
        tracy_timeline: Option<PathBuf>,
        /// Optional process-memory.json from one of the captures.
        #[arg(long)]
        memory: Option<PathBuf>,
        /// Completed saved-profile.json from the same live workload as the captures.
        #[arg(long, conflicts_with = "memory")]
        saved_window: Option<PathBuf>,
    },
    /// Generate Windows x64 Rust stubs from the installed managed import inventory.
    NativeStubs {
        game_dir: PathBuf,
        #[arg(long)]
        cecil: PathBuf,
        #[arg(long)]
        compat: PathBuf,
        #[arg(long)]
        output_dir: PathBuf,
    },
    /// Run one installed ScriptCore status import against a generated stub library.
    NativeProbe {
        game_dir: PathBuf,
        #[arg(long)]
        cecil: PathBuf,
        #[arg(long)]
        compat: PathBuf,
        #[arg(long)]
        library: PathBuf,
        #[arg(long)]
        aliases: PathBuf,
    },
    /// Verify managed task ordering, optionally running a task from the installed assemblies.
    TaskProbe {
        #[arg(long, requires_all = ["cecil", "aliases"])]
        game_dir: Option<PathBuf>,
        #[arg(long, requires = "game_dir")]
        cecil: Option<PathBuf>,
        #[arg(long)]
        compat: PathBuf,
        #[arg(long)]
        library: PathBuf,
        #[arg(long, requires = "game_dir")]
        aliases: Option<PathBuf>,
    },
    /// Report native imports and base-library references from managed assemblies.
    NativeApi {
        game_dir: PathBuf,
        #[arg(long, value_enum, default_value = "md")]
        format: native_api::Format,
        /// Generate ScriptCore specification templates in a new or empty directory.
        #[arg(long, value_name = "DIR")]
        templates: Option<PathBuf>,
    },
    /// Compare game CLR references against a local Mono base-library profile.
    BclCompat {
        game_dir: PathBuf,
        mono_profile_dir: PathBuf,
    },
    /// List the managed assemblies from the installation's Game/Bin packages.
    Assemblies {
        /// Installation root. Defaults to OPENHOOD_GAME_DIR.
        game_dir: Option<PathBuf>,
        /// Write assemblies to this directory for local debugging. Never commit them.
        #[arg(long, value_name = "DIR")]
        extract: Option<PathBuf>,
    },
    /// Compare cold and cached VFS startup for an installed game.
    VfsStats {
        /// Installation root. Defaults to OPENHOOD_GAME_DIR.
        game_dir: Option<PathBuf>,
        /// Optional user-data root containing Mods and installed content.
        #[arg(long)]
        user_dir: Option<PathBuf>,
        /// Optional index cache file. Defaults to the user's cache directory.
        #[arg(long)]
        cache: Option<PathBuf>,
    },
    /// Find localized strings by substring and print their keys.
    Strings {
        /// Installation root. Defaults to OPENHOOD_GAME_DIR.
        game_dir: Option<PathBuf>,
        /// Search locale, such as en-US, ru, or pt-BR.
        #[arg(long, value_parser = parse_locale)]
        lang: u8,
        /// Case-insensitive substring to search for.
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        find: String,
        /// Optional user-data root containing Mods and installed content.
        #[arg(long)]
        user_dir: Option<PathBuf>,
        /// Optional index cache file. Defaults to the user's cache directory.
        #[arg(long)]
        cache: Option<PathBuf>,
    },
    /// List object catalog names, categories, prices, and model keys.
    Objects {
        /// Installation root. Defaults to OPENHOOD_GAME_DIR.
        game_dir: Option<PathBuf>,
        /// Case-insensitive name substring.
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        find: Option<String>,
        /// Name localization, such as en-US or ru.
        #[arg(long, default_value = "en-US", value_parser = parse_locale)]
        lang: u8,
        /// Optional user-data root containing Mods and installed content.
        #[arg(long)]
        user_dir: Option<PathBuf>,
        /// Optional index cache file.
        #[arg(long)]
        cache: Option<PathBuf>,
    },
    /// List character parts, categories, reference counts, and geometry availability.
    CasParts {
        /// Installation root. Defaults to OPENHOOD_GAME_DIR.
        game_dir: Option<PathBuf>,
        /// Optional user-data root containing Mods and installed content.
        #[arg(long)]
        user_dir: Option<PathBuf>,
        /// Optional index cache file. Defaults to the user's cache directory.
        #[arg(long)]
        cache: Option<PathBuf>,
    },
    /// Audit preset and outfit dependencies without displaying character data.
    CasPresets {
        /// Installation root. Defaults to OPENHOOD_GAME_DIR.
        game_dir: Option<PathBuf>,
        /// Optional user-data root containing Mods and installed content.
        #[arg(long)]
        user_dir: Option<PathBuf>,
        /// Optional index cache file.
        #[arg(long)]
        cache: Option<PathBuf>,
        /// Print each unresolved key and the reason to standard error.
        #[arg(long)]
        issues: bool,
    },
    /// Audit lot descriptions and companion resources without displaying lot content.
    LotLinks {
        /// Installation root. Defaults to OPENHOOD_GAME_DIR.
        game_dir: Option<PathBuf>,
        /// Optional user-data root containing Mods and installed content.
        #[arg(long)]
        user_dir: Option<PathBuf>,
        /// Include detailed reasons for unreadable records and missing companions.
        #[arg(long)]
        issues: bool,
    },
    /// Inventory public skeleton and clip header layouts without exporting data.
    MotionFormats {
        /// Installation root. Defaults to OPENHOOD_GAME_DIR.
        game_dir: Option<PathBuf>,
        /// Optional user-data root containing Mods and installed content.
        #[arg(long)]
        user_dir: Option<PathBuf>,
    },
    /// Inventory public audio headers without exporting or decoding sound.
    AudioFormats {
        /// Installation root. Defaults to OPENHOOD_GAME_DIR.
        game_dir: Option<PathBuf>,
        /// Optional user-data root containing Mods and installed content.
        #[arg(long)]
        user_dir: Option<PathBuf>,
    },
    /// Decode one texture from the installation and export a local PNG preview.
    Texture {
        game_dir: PathBuf,
        #[arg(value_parser = parse_tgi)]
        tgi: Tgi,
        #[arg(short, long)]
        output: PathBuf,
        /// Zero-based mip level of the first face.
        #[arg(long, default_value_t = 0)]
        mip: usize,
        #[arg(long)]
        user_dir: Option<PathBuf>,
        #[arg(long)]
        cache: Option<PathBuf>,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let stdout = io::stdout();
    let mut output = BufWriter::new(stdout.lock());
    let result = match cli.command {
        Command::List {
            package,
            type_id,
            json,
        } => list(&package, type_id, json, &mut output),
        Command::Extract {
            package,
            tgi,
            output,
        } => extract(&package, tgi, &output),
        Command::ExtractAll {
            package,
            output,
            type_id,
        } => extract_all(&package, &output, type_id),
        Command::Stats { path } => stats::run(&path, &mut output),
        Command::TraceStats { path, first } => trace_stats::run(&path, first, &mut output),
        Command::ProfileSummary {
            mono,
            tracy,
            tracy_timeline,
            memory,
            saved_window,
        } => profile_summary::run(
            &mono,
            &tracy,
            tracy_timeline.as_deref(),
            memory.as_deref(),
            saved_window.as_deref(),
            &mut output,
        ),
        Command::NativeStubs {
            game_dir,
            cecil,
            compat,
            output_dir,
        } => native_stubs::generate(&game_dir, &cecil, &compat, &output_dir, &mut output),
        Command::NativeProbe {
            game_dir,
            cecil,
            compat,
            library,
            aliases,
        } => native_stubs::probe(&game_dir, &cecil, &compat, &library, &aliases, &mut output),
        Command::TaskProbe {
            game_dir,
            cecil,
            compat,
            library,
            aliases,
        } => task_probe::run(
            &compat,
            &library,
            game_dir
                .as_deref()
                .map(|game_dir| task_probe::InstalledInputs {
                    game_dir,
                    cecil: cecil.as_deref().expect("required with --game-dir"),
                    aliases: aliases.as_deref().expect("required with --game-dir"),
                }),
            &mut output,
        ),
        Command::NativeApi {
            game_dir,
            format,
            templates,
        } => native_api::run(&game_dir, format, templates.as_deref(), &mut output),
        Command::BclCompat {
            game_dir,
            mono_profile_dir,
        } => bcl_compat::run(&game_dir, &mono_profile_dir, &mut output),
        Command::Assemblies { game_dir, extract } => {
            let game_dir = game_dir
                .or_else(|| std::env::var_os("OPENHOOD_GAME_DIR").map(PathBuf::from))
                .context("provide GAME_DIR or set OPENHOOD_GAME_DIR")?;
            assemblies::run(&game_dir, extract.as_deref(), &mut output)
        }
        Command::VfsStats {
            game_dir,
            user_dir,
            cache,
        } => stats::vfs(game_dir, user_dir.as_deref(), cache.as_deref(), &mut output),
        Command::Strings {
            game_dir,
            lang,
            find,
            user_dir,
            cache,
        } => {
            let vfs = open_vfs(game_dir, user_dir.as_deref(), cache.as_deref())?;
            strings::run(&vfs, lang, &find, &mut output)
        }
        Command::Objects {
            game_dir,
            find,
            lang,
            user_dir,
            cache,
        } => {
            let vfs = open_vfs(game_dir, user_dir.as_deref(), cache.as_deref())?;
            objects::run(&vfs, lang, find.as_deref(), &mut output)
        }
        Command::CasParts {
            game_dir,
            user_dir,
            cache,
        } => {
            let vfs = open_vfs(game_dir, user_dir.as_deref(), cache.as_deref())?;
            cas_parts::run(&vfs, &mut output)
        }
        Command::CasPresets {
            game_dir,
            user_dir,
            cache,
            issues,
        } => {
            let vfs = open_vfs(game_dir, user_dir.as_deref(), cache.as_deref())?;
            cas_presets::run(&vfs, issues, &mut output)
        }
        Command::LotLinks {
            game_dir,
            user_dir,
            issues,
        } => {
            let install = discover_install(game_dir, user_dir.as_deref())?;
            lot_links::run(install.sources(), issues, &mut output)
        }
        Command::MotionFormats { game_dir, user_dir } => {
            let vfs = open_vfs(game_dir, user_dir.as_deref(), None)?;
            motion_formats::run(&vfs, &mut output)
        }
        Command::AudioFormats { game_dir, user_dir } => {
            let vfs = open_vfs(game_dir, user_dir.as_deref(), None)?;
            audio_formats::run(&vfs, &mut output)
        }
        Command::Texture {
            game_dir,
            tgi,
            output,
            mip,
            user_dir,
            cache,
        } => {
            let vfs = open_vfs(Some(game_dir), user_dir.as_deref(), cache.as_deref())?;
            export_texture(&vfs, tgi, mip, &output)
        }
    };
    output.flush().context("cannot flush standard output")?;
    result
}

fn discover_install(game_dir: Option<PathBuf>, user_dir: Option<&Path>) -> Result<GameInstall> {
    let game_dir = game_dir
        .or_else(|| std::env::var_os("OPENHOOD_GAME_DIR").map(PathBuf::from))
        .context("provide GAME_DIR or set OPENHOOD_GAME_DIR")?;
    GameInstall::discover_with_user_content(&game_dir, user_dir)
}

fn open_vfs(
    game_dir: Option<PathBuf>,
    user_dir: Option<&Path>,
    cache: Option<&Path>,
) -> Result<Vfs> {
    let sources = discover_install(game_dir, user_dir)?.sources().to_vec();
    match cache {
        Some(path) => Vfs::with_cache(sources, path),
        None => Vfs::new(sources),
    }
}

fn parse_locale(value: &str) -> Result<u8> {
    stbl::locale_id(value).with_context(|| format!("unsupported locale {value:?}"))
}

fn parse_type(value: &str) -> Result<u32> {
    let hex = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .unwrap_or(value);
    ensure!(
        !hex.is_empty() && hex.len() <= 8 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "expected a 32-bit hexadecimal type"
    );
    Ok(u32::from_str_radix(hex, 16)?)
}

fn parse_tgi(value: &str) -> Result<Tgi> {
    Ok(value.parse()?)
}

fn open(path: &Path) -> Result<Package> {
    Package::open(path).with_context(|| format!("cannot open {}", path.display()))
}

fn filtered(package: &Package, type_id: Option<u32>) -> impl Iterator<Item = &IndexEntry> {
    package
        .entries()
        .iter()
        .filter(move |entry| type_id.is_none_or(|wanted| entry.tgi.type_id == wanted))
}

fn list(path: &Path, type_id: Option<u32>, json: bool, output: &mut impl Write) -> Result<()> {
    let package = open(path)?;
    if !json {
        writeln!(
            output,
            "{:<34} {:<5} {:>12} {:>12} Compressed",
            "TGI", "Type", "File bytes", "Memory bytes"
        )?;
    }
    for entry in filtered(&package, type_id) {
        let name = types::name(entry.tgi.type_id);
        if json {
            serde_json::to_writer(
                &mut *output,
                &serde_json::json!({
                    "tgi": entry.tgi.to_string(),
                    "type_name": name,
                    "file_size": entry.file_size,
                    "mem_size": entry.mem_size,
                    "compressed": entry.compressed,
                }),
            )?;
            writeln!(output)?;
        } else {
            writeln!(
                output,
                "{} {:<5} {:>12} {:>12} {}",
                entry.tgi,
                name.unwrap_or(""),
                entry.file_size,
                entry.mem_size,
                entry.compressed
            )?;
        }
    }
    Ok(())
}

fn extract(path: &Path, tgi: Tgi, output: &Path) -> Result<()> {
    let package = open(path)?;
    let entry = package
        .entries()
        .iter()
        .find(|entry| entry.tgi == tgi)
        .with_context(|| format!("resource {tgi} not found in {}", path.display()))?;
    write_resource(&package, entry, output)
}

fn extract_all(path: &Path, output: &Path, type_id: Option<u32>) -> Result<()> {
    let package = open(path)?;
    fs::create_dir_all(output)
        .with_context(|| format!("cannot create directory {}", output.display()))?;
    for entry in filtered(&package, type_id) {
        // Colons in the display form are reserved on Windows.
        let name = entry.tgi.to_string();
        let name = if cfg!(windows) {
            name.replace(':', "_")
        } else {
            name
        };
        write_resource(&package, entry, &output.join(name))?;
    }
    Ok(())
}

fn write_resource(package: &Package, entry: &IndexEntry, output: &Path) -> Result<()> {
    let bytes = package
        .read(entry)
        .with_context(|| format!("cannot read {}", entry.tgi))?;
    write_output(output, |file| Ok(file.write_all(&bytes)?))
}

fn export_texture(vfs: &Vfs, tgi: Tgi, mip: usize, output: &Path) -> Result<()> {
    let entry = vfs
        .get(&tgi)
        .with_context(|| format!("resource {tgi} not found"))?;
    let bytes = vfs.read(&entry)?;
    let texture = texture::parse(&bytes).with_context(|| format!("cannot parse texture {tgi}"))?;
    let level = texture
        .mips()
        .get(mip)
        .with_context(|| format!("texture {tgi} has no mip {mip}"))?;
    let (width, height) = level.dimensions();
    let rgba = texture
        .to_rgba8(mip)
        .with_context(|| format!("cannot decode texture {tgi}"))?;
    write_output(output, |file| {
        Ok(PngEncoder::new(file).write_image(&rgba, width, height, ExtendedColorType::Rgba8)?)
    })
}

fn write_output(output: &Path, write: impl FnOnce(&mut fs::File) -> Result<()>) -> Result<()> {
    let parent = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("cannot stage {}", output.display()))?;
    write(file.as_file_mut()).with_context(|| format!("cannot write {}", output.display()))?;
    file.persist_noclobber(output)
        .with_context(|| format!("cannot create {}", output.display()))?;
    Ok(())
}
