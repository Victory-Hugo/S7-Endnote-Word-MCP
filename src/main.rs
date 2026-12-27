use anyhow::{Context, Result, anyhow, bail, ensure};
use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant},
};
use unicode_casefold::UnicodeCaseFold;
use unicode_normalization::UnicodeNormalization;

#[macro_use]
#[path = "../shared/common.rs"]
mod common;
use common::s;
fn id(v: &V) -> u64 {
    v["id"].as_u64().unwrap_or(0)
}
fn clean(t: &str) -> String {
    // Most individual library fields already have canonical whitespace.
    if t.is_ascii()
        && !t.starts_with(' ')
        && !t.ends_with(' ')
        && !t.as_bytes().iter().any(|&b| (9..=13).contains(&b))
        && !t.contains("  ")
    {
        return t.to_owned();
    }
    let mut out = String::with_capacity(t.len());
    for part in t.split_whitespace() {
        if !out.is_empty() {
            out.push(' ')
        }
        out.push_str(part);
    }
    out
}
fn fold(t: &str) -> String {
    clean(&t.nfkc().case_fold().collect::<String>())
}
fn ext(p: &Path) -> String {
    p.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}
fn take(t: &str, n: usize) -> String {
    t.chars().take(n).collect()
}
fn digest(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn ticket(v: &V) -> String {
    digest(v.to_string())
}
fn random() -> Result<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| anyhow!("{e}"))?;
    Ok(format!("{:032x}", u128::from_be_bytes(b)))
}
fn json_read(p: &Path) -> Result<V> {
    Ok(serde_json::from_str(
        fs::read_to_string(p)?.trim_start_matches('\u{feff}'),
    )?)
}
fn save_json(p: &Path, v: &V) -> Result<()> {
    fs::write(p, serde_json::to_vec_pretty(v)?)?;
    Ok(())
}
fn child<'a, 'b>(n: Node<'a, 'b>, path: &str) -> Option<Node<'a, 'b>> {
    path.split('/').try_fold(n, |a, k| {
        a.children()
            .find(|b| b.is_element() && b.tag_name().name() == k)
    })
}
fn texts(n: Node) -> String {
    n.descendants()
        .filter(Node::is_text)
        .filter_map(|i| i.text())
        .collect()
}
fn field(n: Node, path: &str) -> String {
    child(n, path)
        .map(|x| texts(x).trim().to_owned())
        .unwrap_or_default()
}
fn parent(p: &Path) -> &Path {
    p.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
fn tmp(root: &Path, prefix: &str) -> Result<tempfile::TempDir> {
    Ok(tempfile::Builder::new().prefix(prefix).tempdir_in(root)?)
}
fn page(start: usize, limit: usize) -> Result<()> {
    ensure!(
        start > 0 && (1..=100).contains(&limit) && start.checked_add(limit).is_some(),
        "start >= 1, limit 1..100"
    );
    Ok(())
}
mod accept;
mod audit;
mod clients;
mod conversion;
mod doc;
mod import;
mod mcp;
mod metadata;
mod native;
mod records;
mod repair;
mod sources;
#[path = "../shared/temporary.rs"]
mod temporary;
mod workflow;
use clap::{Args, Parser, Subcommand};
#[derive(Parser)]
#[command(
    version,
    about = "EndNote Bridge for WSL and native Word CWYW",
    after_help = "Launch a client with generated settings using endnote-bridge launch DIR codex|claude [ARGS]"
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}
#[derive(Args)]
struct Project {
    #[arg(long)]
    root: PathBuf,
    #[arg(long)]
    library: PathBuf,
}
#[derive(Args)]
struct Placement {
    document: PathBuf,
    #[arg(long)]
    library: PathBuf,
    #[arg(long)]
    plan: PathBuf,
}
#[derive(Args)]
struct Apply {
    #[command(flatten)]
    plan: Placement,
    #[arg(long)]
    token: String,
    #[arg(long)]
    output: PathBuf,
}
#[derive(Subcommand)]
enum Cmd {
    Smoke(Project),
    AcceptDesktop {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        test_library: Option<PathBuf>,
        #[arg(long,default_value="ris",value_parser=["ris","enw"])]
        route: String,
        #[arg(long,default_value="all",value_parser=["ui","word","import","all"])]
        step: String,
    },
    Benchmark {
        #[arg(long, default_value_t = 12000)]
        rows: usize,
        #[arg(long, default_value_t = 120)]
        groups: usize,
        #[arg(long, default_value_t = 3)]
        runs: usize,
        #[arg(long)]
        server: Option<PathBuf>,
    },
    CheckCwyw {
        #[arg(long)]
        document: PathBuf,
        #[arg(long)]
        library: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
    AcceptMcp {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        test_library: PathBuf,
    },
    Serve {
        #[command(flatten)]
        project: Project,
        #[arg(long)]
        read_only: bool,
    },
    Clients {
        #[command(flatten)]
        project: Project,
        #[arg(long)]
        read_only: bool,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    Search {
        #[arg(long)]
        library: PathBuf,
        query: String,
        #[arg(long, default_value_t = 15)]
        limit: usize,
    },
    Inspect {
        document: PathBuf,
        #[arg(long, default_value = "")]
        query: String,
        #[arg(long, default_value_t = 1)]
        start: usize,
        #[arg(long, default_value_t = 12)]
        limit: usize,
        #[arg(long)]
        summary: bool,
    },
    Audit {
        document: PathBuf,
        #[arg(long)]
        library: PathBuf,
        #[arg(long)]
        include_matches: bool,
        #[arg(long, default_value_t = 1)]
        start: usize,
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Find numbers detached from native fields. Write a repaired copy with --output.
    Repair {
        document: PathBuf,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    Preview(Placement),
    Apply(Apply),
    Stage(Apply),
    Verify {
        #[command(flatten)]
        plan: Placement,
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        token: Option<String>,
    },
    Probe {
        #[arg(long)]
        root: PathBuf,
        #[arg(long)]
        library: Option<PathBuf>,
    },
    Import {
        #[arg(value_parser=["probe","preview","import","verify","release","dialogs"])]
        action: String,
        #[command(flatten)]
        project: Project,
        #[arg(long)]
        doi: Vec<String>,
        #[arg(long)]
        ris: Option<PathBuf>,
        #[arg(long)]
        metadata: Option<PathBuf>,
        #[arg(long,default_value="ris",value_parser=["ris","enw"])]
        route: String,
        #[arg(long)]
        token: Option<String>,
        #[arg(long)]
        confirmed_no_pending_dialog_or_import: bool,
    },
}
fn execute(p: Placement, token: Option<&str>, output: Option<&Path>, action: &str) -> Result<V> {
    let d = doc::Doc::open(&p.document)?;
    let rows = records::load(&p.library)?;
    let req: Vec<workflow::Request> = serde_json::from_value(json_read(&p.plan)?)?;
    let plan = workflow::plan(
        &d,
        &p.document,
        &p.library,
        &records::Lookup::new(&rows),
        &req,
    )?;
    if let Some(t) = token {
        ensure!(
            plan.preview["token"] == t,
            "Preview expired. Review placements again"
        )
    }
    let Some(out) = output else {
        return Ok(plan.preview);
    };
    if action == "verify" {
        workflow::verify(&plan, out)
    } else {
        workflow::run(&d, &plan, &p.library, out, action == "stage")
    }
}
fn run() -> Result<Option<V>> {
    if clients::entry()? {
        return Ok(None);
    }
    use Cmd::*;
    Ok(Some(match Cli::parse().command {
        Smoke(p) => accept::smoke(&p.root, &p.library)?,
        AcceptDesktop {
            root,
            test_library,
            route,
            step,
        } => accept::desktop(&root, test_library.as_deref(), &route, &step)?,
        Benchmark {
            rows,
            groups,
            runs,
            server,
        } => accept::benchmark(rows, groups, runs, server)?,
        CheckCwyw {
            document,
            library,
            out,
        } => accept::roundtrip(&document, &library, &out)?,
        AcceptMcp { root, test_library } => {
            println!("{}", accept::mcp(&root, &test_library)?);
            return Ok(None);
        }
        Serve {
            project: p,
            read_only,
        } => {
            mcp::Server::new(&p.root, &p.library, read_only)?.serve()?;
            return Ok(None);
        }
        Clients {
            project: p,
            read_only,
            out,
        } => {
            clients::generate(&p.root, &p.library, read_only, out.as_deref())?;
            return Ok(None);
        }
        Search {
            library,
            query,
            limit,
        } => json!(records::Search::default().query(&library, &query, limit)?.1),
        Inspect {
            document,
            query,
            start,
            limit,
            summary,
        } => {
            let d = doc::Doc::open(&document)?;
            if summary {
                d.summary()
            } else {
                d.view(start, limit, &query)?
            }
        }
        Repair { document, output } => repair::run(&document, output.as_deref())?,
        Audit {
            document,
            library,
            include_matches,
            start,
            limit,
        } => audit::audit(
            &doc::Doc::open(&document)?,
            &records::load(&library)?,
            start,
            limit,
            include_matches,
        )?,
        Preview(p) => execute(p, None, None, "preview")?,
        Apply(a) => execute(a.plan, Some(&a.token), Some(&a.output), "apply")?,
        Stage(a) => execute(a.plan, Some(&a.token), Some(&a.output), "stage")?,
        Verify {
            plan,
            token,
            output,
        } => execute(plan, token.as_deref(), Some(&output), "verify")?,
        Probe { root, library } => native::probe(&root, library.as_deref())?,
        Import {
            action,
            project: p,
            doi,
            ris,
            metadata,
            route,
            token,
            confirmed_no_pending_dialog_or_import,
        } => {
            let engine = import::Imports::new(&p.root, &p.library)?;
            match action.as_str() {
                "probe" => engine.probe()?,
                "preview" => engine.preview(
                    &metadata
                        .as_deref()
                        .map(json_read)
                        .transpose()?
                        .unwrap_or_default(),
                    &json!(doi),
                    ris.as_deref(),
                    &route,
                )?,
                action => {
                    ensure!(
                        action != "release" || confirmed_no_pending_dialog_or_import,
                        "Check all pending operations before using --confirmed-no-pending-dialog-or-import"
                    );
                    engine.action(action, token.as_deref().context("--token required")?)?
                }
            }
        }
    }))
}
fn main() {
    match run() {
        Ok(Some(v)) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap());
            if v["ok"] == false || v["verified"] == false || v["status"] == "conflict" {
                std::process::exit(2)
            }
        }
        Ok(None) => (),
        Err(e) => {
            eprintln!("{}", json!({"status":"error","error":format!("{e:#}")}));
            std::process::exit(1)
        }
    }
}

#[cfg(test)]
mod tests;
