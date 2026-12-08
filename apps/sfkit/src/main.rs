// SPDX-License-Identifier: GPL-3.0-or-later
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! sfkit — the project's CLI: the first of the three fronts of the command registry
//! (`docs/AGENT_SURFACE.md`). The same registry is served over TCP by `sfkit control` and over
//! stdio by `sfkit mcp`; all three live in the library and share one vocabulary.

use clap::{Parser, Subcommand};
use sf_core::error::R;
use sfkit::sfsf_port;
use sfkit::{commands, control, mcp, wire};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "sfkit",
    version,
    about = "OpenForce developer kit: corpora, game-world commands, verification."
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Corpus census: walk the install/corpus roots and print (optionally write) the manifest.
    Corpus {
        /// Fail when a corpus root is absent (CI/nightly mode).
        #[arg(long)]
        require: bool,
        /// Write the manifest JSON here (default: stdout only).
        #[arg(long)]
        out: Option<PathBuf>,
        /// Override the installation root.
        #[arg(long)]
        install: Option<PathBuf>,
        /// Override the unpacked-asset corpus root.
        #[arg(long)]
        corpus: Option<PathBuf>,
    },
    /// The peer-oracle parity runner (T17.7): compare our readers with the rewrite's CLIs.
    Parity {
        /// Where to search for the peer build (default: <tree>/rewrite/build).
        #[arg(long)]
        peer_root: Option<PathBuf>,
        #[arg(long)]
        install: Option<PathBuf>,
        #[arg(long)]
        corpus: Option<PathBuf>,
        /// How many ChunkFiles to sample (deterministic: sorted by path, first N).
        #[arg(long)]
        chunk_files: Option<usize>,
        /// How many PAKs to sample (deterministic: sorted by path, first N).
        #[arg(long)]
        paks: Option<usize>,
        /// How many meshes to sample (deterministic: sorted by path, even stride N).
        #[arg(long)]
        meshes: Option<usize>,
        /// Fail when a peer or a corpus root is absent (CI/nightly mode).
        #[arg(long)]
        require: bool,
        /// Write the report here, under the run directory (default: reports/parity.json).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// The performance harness (T17.5): walk, load, game-world throughput, best-of-N.
    Perf {
        #[arg(long)]
        install: Option<PathBuf>,
        #[arg(long)]
        corpus: Option<PathBuf>,
        /// How many maps the load workload loads.
        #[arg(long)]
        maps: Option<usize>,
        /// How many ChunkFiles the container walk samples.
        #[arg(long)]
        files: Option<usize>,
        /// How many ticks the throughput workload advances.
        #[arg(long)]
        ticks: Option<u64>,
        /// How many times each workload runs; the best is reported.
        #[arg(long)]
        n: Option<usize>,
        /// Fail when neither corpus root is present (CI/nightly mode).
        #[arg(long)]
        require: bool,
        /// Write the report here, under the run directory (default: reports/perf.json).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// The command registry: list, help, or call.
    Command {
        #[command(subcommand)]
        command: CommandCmd,
    },
    /// Subdivide the install's models into `<gamedata>/models_hd/*.glb` (ASSETS-03). The registry
    /// command is `assets.hdmesh`; this is the same call from the CLI.
    Hdmesh {
        #[arg(long)]
        corpus: Option<PathBuf>,
        #[arg(long)]
        out: Option<PathBuf>,
        /// Only these stems (comma-separated).
        #[arg(long)]
        names: Option<String>,
        /// building | nature | figure.
        #[arg(long)]
        category: Option<String>,
        /// Stop after this many conversions.
        #[arg(long)]
        limit: Option<usize>,
        /// Reconvert even when the manifest says the model is up to date.
        #[arg(long)]
        force: bool,
        /// Figure detail (O5-42): segments per source edge, 3 (default) or 4 (High).
        #[arg(long)]
        figure_segments: Option<u32>,
        /// Make the second figure set of Model quality Extreme (ASSETS-03-18): every figure at 4
        /// segments into `models_hd_extreme/`, sealed as `models_hd_extreme.ofpak`.
        #[arg(long)]
        extreme: bool,
    },
    /// Port an SFSF example mod's C++ to an OpenForce Lua skeleton (SFSF-COMPAT B stage 4):
    /// registrations become `SFSF.*.Register` handlers, `api->` calls are rewritten by the
    /// mapping table, struct-field accesses become TODOs with a report.
    SfsfPort {
        /// The mod's C++ file.
        #[arg(long)]
        file: PathBuf,
        /// Where the twin skeleton and the report are written (default: target/).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Verify a corpus area (containers first; more areas as they land).
    Verify {
        #[command(subcommand)]
        command: VerifyCmd,
    },
    /// The JSON control channel: newline-delimited JSON over a loopback socket. Off unless
    /// started here; every line is answered by the same registry as the CLI and MCP.
    Control {
        /// Interface to bind. Must be loopback; anything else is refused.
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// TCP port (0 asks the OS for a free one, which is then printed).
        #[arg(long, default_value_t = 7978)]
        port: u16,
        /// Where the session writes; the installation is never written to.
        #[arg(long, default_value = ".")]
        run_dir: PathBuf,
        /// Bounded run: the session may advance at most this many ticks in total.
        #[arg(long)]
        ticks: Option<u64>,
    },
    /// The MCP server over stdio (JSON-RPC 2.0), derived from the registry.
    Mcp {
        /// Where the session writes; the installation is never written to.
        #[arg(long, default_value = ".")]
        run_dir: PathBuf,
    },
}

#[derive(Subcommand)]
enum VerifyCmd {
    /// Census every PAK and ChunkFile the readers can walk.
    Containers {
        #[arg(long)]
        install: Option<PathBuf>,
        #[arg(long)]
        corpus: Option<PathBuf>,
        /// Fail when a corpus root is absent (CI/nightly mode).
        #[arg(long)]
        require: bool,
        /// Write the report JSON here (default: reports/verify-containers.json).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Census the game database: every chunk of GameData.cff, plus the mod sample.
    Database {
        #[arg(long)]
        install: Option<PathBuf>,
        #[arg(long)]
        require: bool,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Census the retail savegames: parse, classify, reseal and coverage.
    Saves {
        #[arg(long)]
        install: Option<PathBuf>,
        #[arg(long)]
        require: bool,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Census the maps: the 181-file corpus with projections and preservation.
    Maps {
        #[arg(long)]
        corpus: Option<PathBuf>,
        #[arg(long)]
        require: bool,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Census the meshes: 5,861 .msb files parsed, validated and re-encoded.
    Assets {
        #[arg(long)]
        corpus: Option<PathBuf>,
        #[arg(long)]
        require: bool,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Decode every .dds/.tga in the corpus and check the container re-encode.
    Textures {
        #[arg(long)]
        corpus: Option<PathBuf>,
        #[arg(long)]
        require: bool,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Mount the whole corpus through the VFS and read a real chunk end to end.
    Vfs {
        #[arg(long)]
        install: Option<PathBuf>,
        #[arg(long)]
        corpus: Option<PathBuf>,
        #[arg(long)]
        require: bool,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Compile every official .lua script (default corpus: game_data/lua_sources).
    Lua {
        #[arg(long)]
        corpus: Option<PathBuf>,
        #[arg(long)]
        require: bool,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Load every compiled Lua 4.0 chunk the install's PAKs carry.
    Luac {
        #[arg(long)]
        install: Option<PathBuf>,
        #[arg(long)]
        require: bool,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Check an .ofpak (or every .ofpak in a folder) end to end: names, index against the
    /// archive, every entry's size and hash.
    Package {
        /// The package file, or a folder whose .ofpak files are all checked.
        #[arg(long)]
        path: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum CommandCmd {
    /// List commands (id + summary).
    List {
        #[arg(long)]
        json: bool,
    },
    /// Print one command's schema.
    Schema { id: String },
    /// Call one command with a JSON params object.
    Call {
        id: String,
        /// Params as a JSON object, e.g. '{"value":"x"}'.
        #[arg(long, default_value = "{}")]
        params: String,
    },
    /// Answer a stream of JSON-lines requests, sharing one session across them (the same
    /// request shape the control channel speaks).
    Batch {
        /// Requests file (JSON lines); default: stdin.
        #[arg(long)]
        file: Option<PathBuf>,
    },
}

fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> R<()> {
    match cli.command {
        Cmd::Corpus {
            require,
            out,
            install,
            corpus,
        } => {
            let mut params = serde_json::json!({ "require": require });
            let params_map = match params.as_object_mut() {
                Some(m) => m,
                None => {
                    return Err(
                        sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
                            .context("params object is not an object"),
                    )
                }
            };
            let mut put = |key: &str, value: Option<PathBuf>| {
                if let Some(v) = value {
                    params_map.insert(key.to_string(), serde_json::json!(v.to_string_lossy()));
                }
            };
            put("out", out);
            put("install", install);
            put("corpus", corpus);
            let result = {
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let ctx = commands::Context::new_cli(cwd);
                call_command_with(&ctx, "corpus.manifest", &params)?
            };
            println!("{result}");
        }
        Cmd::Parity {
            peer_root,
            install,
            corpus,
            chunk_files,
            paks,
            meshes,
            require,
            out,
        } => {
            let mut params = serde_json::json!({ "require": require });
            let params_map = match params.as_object_mut() {
                Some(m) => m,
                None => {
                    return Err(
                        sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
                            .context("params object is not an object"),
                    )
                }
            };
            let mut put = |key: &str, value: Option<PathBuf>| {
                if let Some(v) = value {
                    params_map.insert(key.to_string(), serde_json::json!(v.to_string_lossy()));
                }
            };
            put("peer_root", peer_root);
            put("install", install);
            put("corpus", corpus);
            put("out", out);
            if let Some(n) = chunk_files {
                params_map.insert("chunk_files".to_string(), serde_json::json!(n));
            }
            if let Some(n) = paks {
                params_map.insert("paks".to_string(), serde_json::json!(n));
            }
            if let Some(n) = meshes {
                params_map.insert("meshes".to_string(), serde_json::json!(n));
            }
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let ctx = commands::Context::new_cli(cwd);
            let result = call_command_with(&ctx, "parity.run", &params)?;
            println!("{result}");
        }
        Cmd::Perf {
            install,
            corpus,
            maps,
            files,
            ticks,
            n,
            require,
            out,
        } => {
            let mut params = serde_json::json!({ "require": require });
            let params_map = match params.as_object_mut() {
                Some(m) => m,
                None => {
                    return Err(
                        sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
                            .context("params object is not an object"),
                    )
                }
            };
            let mut put = |key: &str, value: Option<PathBuf>| {
                if let Some(v) = value {
                    params_map.insert(key.to_string(), serde_json::json!(v.to_string_lossy()));
                }
            };
            put("install", install);
            put("corpus", corpus);
            put("out", out);
            if let Some(value) = maps {
                params_map.insert("maps".to_string(), serde_json::json!(value));
            }
            if let Some(value) = files {
                params_map.insert("files".to_string(), serde_json::json!(value));
            }
            if let Some(value) = ticks {
                params_map.insert("ticks".to_string(), serde_json::json!(value));
            }
            if let Some(value) = n {
                params_map.insert("n".to_string(), serde_json::json!(value));
            }
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let ctx = commands::Context::new_cli(cwd);
            let result = call_command_with(&ctx, "perf.run", &params)?;
            println!("{result}");
        }
        Cmd::Verify { command } => match command {
            VerifyCmd::Containers {
                install,
                corpus,
                require,
                out,
            } => {
                let mut params = serde_json::json!({ "require": require });
                let params_map = match params.as_object_mut() {
                    Some(m) => m,
                    None => {
                        return Err(
                            sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
                                .context("params object is not an object"),
                        )
                    }
                };
                let mut put = |key: &str, value: Option<PathBuf>| {
                    if let Some(v) = value {
                        params_map.insert(key.to_string(), serde_json::json!(v.to_string_lossy()));
                    }
                };
                put("install", install);
                put("corpus", corpus);
                put("out", out);
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let ctx = commands::Context::new_cli(cwd);
                let result = call_command_with(&ctx, "verify.containers", &params)?;
                println!("{result}");
            }
            VerifyCmd::Database {
                install,
                require,
                out,
            } => {
                let mut params = serde_json::json!({ "require": require });
                let params_map = match params.as_object_mut() {
                    Some(m) => m,
                    None => {
                        return Err(
                            sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
                                .context("params object is not an object"),
                        )
                    }
                };
                let mut put = |key: &str, value: Option<PathBuf>| {
                    if let Some(v) = value {
                        params_map.insert(key.to_string(), serde_json::json!(v.to_string_lossy()));
                    }
                };
                put("install", install);
                put("out", out);
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let ctx = commands::Context::new_cli(cwd);
                let result = call_command_with(&ctx, "verify.database", &params)?;
                println!("{result}");
            }
            VerifyCmd::Saves {
                install,
                require,
                out,
            } => {
                let mut params = serde_json::json!({ "require": require });
                let params_map = match params.as_object_mut() {
                    Some(m) => m,
                    None => {
                        return Err(
                            sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
                                .context("params object is not an object"),
                        )
                    }
                };
                let mut put = |key: &str, value: Option<PathBuf>| {
                    if let Some(v) = value {
                        params_map.insert(key.to_string(), serde_json::json!(v.to_string_lossy()));
                    }
                };
                put("install", install);
                put("out", out);
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let ctx = commands::Context::new_cli(cwd);
                let result = call_command_with(&ctx, "verify.saves", &params)?;
                println!("{result}");
            }
            VerifyCmd::Maps {
                corpus,
                require,
                out,
            } => {
                let mut params = serde_json::json!({ "require": require });
                let params_map = match params.as_object_mut() {
                    Some(m) => m,
                    None => {
                        return Err(
                            sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
                                .context("params object is not an object"),
                        )
                    }
                };
                let mut put = |key: &str, value: Option<PathBuf>| {
                    if let Some(v) = value {
                        params_map.insert(key.to_string(), serde_json::json!(v.to_string_lossy()));
                    }
                };
                put("corpus", corpus);
                put("out", out);
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let ctx = commands::Context::new_cli(cwd);
                let result = call_command_with(&ctx, "verify.maps", &params)?;
                println!("{result}");
            }
            VerifyCmd::Assets {
                corpus,
                require,
                out,
            } => {
                let mut params = serde_json::json!({ "require": require });
                let params_map = match params.as_object_mut() {
                    Some(m) => m,
                    None => {
                        return Err(
                            sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
                                .context("params object is not an object"),
                        )
                    }
                };
                let mut put = |key: &str, value: Option<PathBuf>| {
                    if let Some(v) = value {
                        params_map.insert(key.to_string(), serde_json::json!(v.to_string_lossy()));
                    }
                };
                put("corpus", corpus);
                put("out", out);
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let ctx = commands::Context::new_cli(cwd);
                let result = call_command_with(&ctx, "verify.assets", &params)?;
                println!("{result}");
            }
            VerifyCmd::Vfs {
                install,
                corpus,
                require,
                out,
            } => {
                let mut params = serde_json::json!({ "require": require });
                let params_map = match params.as_object_mut() {
                    Some(m) => m,
                    None => {
                        return Err(
                            sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
                                .context("params object is not an object"),
                        )
                    }
                };
                let mut put = |key: &str, value: Option<PathBuf>| {
                    if let Some(v) = value {
                        params_map.insert(key.to_string(), serde_json::json!(v.to_string_lossy()));
                    }
                };
                put("install", install);
                put("corpus", corpus);
                put("out", out);
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let ctx = commands::Context::new_cli(cwd);
                let result = call_command_with(&ctx, "verify.vfs", &params)?;
                println!("{result}");
            }
            VerifyCmd::Textures {
                corpus,
                require,
                out,
            } => {
                let mut params = serde_json::json!({ "require": require });
                let params_map = match params.as_object_mut() {
                    Some(m) => m,
                    None => {
                        return Err(
                            sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
                                .context("params object is not an object"),
                        )
                    }
                };
                let mut put = |key: &str, value: Option<PathBuf>| {
                    if let Some(v) = value {
                        params_map.insert(key.to_string(), serde_json::json!(v.to_string_lossy()));
                    }
                };
                put("corpus", corpus);
                put("out", out);
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let ctx = commands::Context::new_cli(cwd);
                let result = call_command_with(&ctx, "verify.textures", &params)?;
                println!("{result}");
            }
            VerifyCmd::Lua {
                corpus,
                require,
                out,
            } => {
                let mut params = serde_json::json!({ "require": require });
                let params_map = match params.as_object_mut() {
                    Some(m) => m,
                    None => {
                        return Err(
                            sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
                                .context("params object is not an object"),
                        )
                    }
                };
                let mut put = |key: &str, value: Option<PathBuf>| {
                    if let Some(v) = value {
                        params_map.insert(key.to_string(), serde_json::json!(v.to_string_lossy()));
                    }
                };
                put("corpus", corpus);
                put("out", out);
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let ctx = commands::Context::new_cli(cwd);
                let result = call_command_with(&ctx, "verify.lua", &params)?;
                println!("{result}");
            }
            VerifyCmd::Luac {
                install,
                require,
                out,
            } => {
                let mut params = serde_json::json!({ "require": require });
                let params_map = match params.as_object_mut() {
                    Some(m) => m,
                    None => {
                        return Err(
                            sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
                                .context("params object is not an object"),
                        )
                    }
                };
                let mut put = |key: &str, value: Option<PathBuf>| {
                    if let Some(v) = value {
                        params_map.insert(key.to_string(), serde_json::json!(v.to_string_lossy()));
                    }
                };
                put("install", install);
                put("out", out);
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let ctx = commands::Context::new_cli(cwd);
                let result = call_command_with(&ctx, "verify.luac", &params)?;
                println!("{result}");
            }
            VerifyCmd::Package { path, out } => {
                let mut params = serde_json::json!({ "path": path.to_string_lossy() });
                if let Some(object) = params.as_object_mut() {
                    if let Some(out) = out {
                        object.insert("out".to_string(), serde_json::json!(out.to_string_lossy()));
                    }
                }
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let ctx = commands::Context::new_cli(cwd);
                let result = call_command_with(&ctx, "verify.package", &params)?;
                println!("{result}");
            }
        },
        Cmd::SfsfPort { file, out } => {
            let out = out.unwrap_or_else(|| PathBuf::from("target"));
            let summary = sfsf_port::run(&file, &out)?;
            println!("{summary}");
        }
        Cmd::Hdmesh {
            corpus,
            out,
            names,
            category,
            limit,
            force,
            figure_segments,
            extreme,
        } => {
            let mut params = serde_json::json!({ "force": force, "extreme": extreme });
            let params_map = match params.as_object_mut() {
                Some(m) => m,
                None => {
                    return Err(
                        sf_core::error::Error::new(sf_core::error::ErrorKind::Internal)
                            .context("params object is not an object"),
                    )
                }
            };
            let mut put = |key: &str, value: Option<PathBuf>| {
                if let Some(v) = value {
                    params_map.insert(key.to_string(), serde_json::json!(v.to_string_lossy()));
                }
            };
            put("corpus", corpus);
            put("out", out);
            if let Some(value) = names {
                let list: Vec<String> = value
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                params_map.insert("names".to_string(), serde_json::json!(list));
            }
            if let Some(value) = category {
                params_map.insert("category".to_string(), serde_json::json!(value));
            }
            if let Some(value) = limit {
                params_map.insert("limit".to_string(), serde_json::json!(value));
            }
            if let Some(value) = figure_segments {
                params_map.insert("figure_segments".to_string(), serde_json::json!(value));
            }
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            let ctx = commands::Context::new_cli(cwd);
            let result = call_command_with(&ctx, "assets.hdmesh", &params)?;
            println!("{result}");
        }
        Cmd::Command { command } => match command {
            CommandCmd::List { json } => {
                if json {
                    let items: Vec<_> = commands::COMMANDS
                        .iter()
                        .map(|c| serde_json::json!({ "id": c.id, "summary": c.summary, "params": serde_json::from_str::<serde_json::Value>(c.params).unwrap_or(serde_json::json!(null)) }))
                        .collect();
                    println!("{}", serde_json::Value::Array(items));
                } else {
                    for c in commands::COMMANDS {
                        println!("{:<20} {}", c.id, c.summary);
                    }
                }
            }
            CommandCmd::Schema { id } => match commands::by_id(&id) {
                Some(c) => println!("{}\n\n{}\n\nparams schema: {}", c.id, c.summary, c.params),
                None => return Err(unknown_command(&id)),
            },
            CommandCmd::Call { id, params } => {
                let parsed: serde_json::Value = serde_json::from_str(&params).map_err(|e| {
                    sf_core::error::Error::new(sf_core::error::ErrorKind::Schema)
                        .context("params must be a JSON object")
                        .context(e.to_string())
                })?;
                let cwd = std::env::current_dir().map_err(|e| {
                    sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                        .context("current_dir")
                        .context(e.to_string())
                })?;
                let ctx = commands::Context::new_cli(cwd);
                println!("{}", call_command_with(&ctx, &id, &parsed)?);
            }
            CommandCmd::Batch { file } => {
                let cwd = std::env::current_dir().map_err(|e| {
                    sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                        .context("current_dir")
                        .context(e.to_string())
                })?;
                let ctx = commands::Context::new_cli(cwd);
                match file {
                    Some(path) => {
                        let bytes = std::fs::read(&path).map_err(|e| {
                            sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                                .context(format!("read {}", path.display()))
                                .context(e.to_string())
                        })?;
                        let mut reader = std::io::BufReader::new(std::io::Cursor::new(bytes));
                        let stdout = std::io::stdout();
                        let mut out = stdout.lock();
                        wire::serve_lines(&ctx, &mut reader, &mut out)?;
                    }
                    None => {
                        let stdin = std::io::stdin();
                        let mut reader = std::io::BufReader::new(stdin.lock());
                        let stdout = std::io::stdout();
                        let mut out = stdout.lock();
                        wire::serve_lines(&ctx, &mut reader, &mut out)?;
                    }
                }
            }
        },
        Cmd::Control {
            host,
            port,
            run_dir,
            ticks,
        } => {
            let ctx = match ticks {
                Some(budget) => commands::Context::with_budget(run_dir, budget),
                None => commands::Context::new(run_dir),
            };
            let listener = control::bind(&host, port)?;
            println!(
                "{}",
                serde_json::json!({ "event": "control.listening", "addr": control::describe(&listener)? })
            );
            std::io::Write::flush(&mut std::io::stdout()).map_err(|e| {
                sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
                    .context("flush the listening line")
                    .context(e.to_string())
            })?;
            control::serve(&listener, &ctx)?;
        }
        Cmd::Mcp { run_dir } => {
            let ctx = commands::Context::new(run_dir);
            mcp::serve_stdio(&ctx)?;
        }
    }
    Ok(())
}

fn call_command_with(
    ctx: &commands::Context,
    id: &str,
    params: &serde_json::Value,
) -> R<serde_json::Value> {
    commands::dispatch(ctx, id, params)
}

fn unknown_command(id: &str) -> sf_core::error::Error {
    commands::unknown_command(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_and_call_work_locally() {
        // The registry is the contract; calling it locally is what `command call` does.
        let id = "echo";
        assert!(commands::by_id(id).is_some());
        let ctx = commands::Context::new(std::env::temp_dir());
        let out = call_command_with(&ctx, "echo", &serde_json::json!({"value":"s1"})).unwrap();
        assert_eq!(out.get("value").and_then(|v| v.as_str()), Some("s1"));
    }
}
