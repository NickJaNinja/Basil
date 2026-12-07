//! `cargo xtask <command>`: Basil project automation, in Rust (no Node, no shell scripts).

#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a CLI reports to its terminal"
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

type Result<T = ()> = std::result::Result<T, String>;

const HELP: &str = "\
cargo xtask <command>

  setup      Install/check the toolchain: wasm-bindgen-cli (matching Cargo.lock), trunk,
             and a chromedriver matching the local Chrome (cached in target/webdriver);
             install the git hooks
  hooks      Install the git hooks only (git config core.hooksPath .githooks)
  lint       docs-check + fmt check + clippy on native and wasm32, every warning denied. CI, the
             pre-commit hook and agents all run this
  docs-check Links in AGENTS.md, README.md and docs/ resolve, invariant IDs exist, every ADR is
             indexed and has a status, every plan has a status
  precommit  What the git pre-commit hook runs: `lint` if the commit touches Rust or Cargo files,
             `docs-check` if it touches only Markdown
  agent-hook post-edit | stop: what coding agents' hooks run (Claude Code: .claude/settings.json).
             post-edit formats; stop fails (exit 2) while the check uncommitted changes need fails
  dev      Serve the demo viewer with live reload (trunk serve) on http://localhost:5173
  desktop    Run the native desktop app (gpui, macOS). BASIL_BENCH=<frames> orbits and
             reports frame costs, then exits
  build      Release build of the demo viewer (apps/viewer/dist) and the npm package
  package    Generate the typed npm package from basil-wasm into target/npm/basil
  test       Run every test tier:
               1. native: core, conformance suite, fixtures, render invariants, generated docs/types
               2. wasm-bindgen tests in headless Chrome (fixture replay through the JS API, canvas viewer)
               3. WebDriver end-to-end tests driving the demo app with real mouse/keyboard input
             Flags: --native (tier 1 only), --browser (tiers 2 and 3 only)
  ci         lint + every test tier
  bless      Re-record fixture expectations and regenerate docs/invariants.md and types.d.ts
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    let result = match args.first().map(String::as_str) {
        Some("setup") => setup(),
        Some("hooks") => hooks(),
        Some("lint") => lint(),
        Some("docs-check") => docs_check(),
        Some("precommit") => precommit(),
        Some("agent-hook") => return agent_hook(&rest),
        Some("dev") => dev(&rest),
        Some("desktop") => desktop(&rest),
        Some("build") => build(),
        Some("package") => package(),
        Some("test") => test(&rest),
        Some("ci") => ci(),
        Some("bless") => bless(),
        _ => {
            print!("{HELP}");
            Ok(())
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("\nxtask: {e}");
            ExitCode::FAILURE
        }
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives one level below the workspace root")
        .to_path_buf()
}

fn cargo() -> Command {
    let mut c = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
    c.current_dir(root());
    c
}

fn run(mut cmd: Command) -> Result {
    let shown = format!(
        "{} {}",
        cmd.get_program().to_string_lossy(),
        cmd.get_args()
            .map(|a| a.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
    );
    eprintln!("\x1b[1m$ {shown}\x1b[0m");
    let status = cmd
        .status()
        .map_err(|e| format!("could not start `{shown}`: {e}"))?;
    status
        .success()
        .then_some(())
        .ok_or(format!("`{shown}` failed ({status})"))
}

fn output(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The wasm-bindgen version in Cargo.lock; the CLI must match it exactly.
fn wasm_bindgen_version() -> Result<String> {
    let lock = std::fs::read_to_string(root().join("Cargo.lock")).map_err(|e| e.to_string())?;
    let mut lines = lock.lines();
    while let Some(line) = lines.next() {
        if line == "name = \"wasm-bindgen\"" {
            let v = lines.next().unwrap_or_default();
            return Ok(v
                .trim_start_matches("version = ")
                .trim_matches('"')
                .to_string());
        }
    }
    Err("wasm-bindgen not found in Cargo.lock".into())
}

// ---------------------------------------------------------------------------------- setup

fn setup() -> Result {
    hooks()?;
    let want = wasm_bindgen_version()?;
    let have = output("wasm-bindgen", &["--version"]).unwrap_or_default();
    if !have.ends_with(&want) {
        let mut c = cargo();
        c.args([
            "install",
            "wasm-bindgen-cli",
            "--locked",
            "--version",
            &want,
        ]);
        run(c)?;
    }
    if output("trunk", &["--version"]).is_none() {
        let mut c = cargo();
        c.args(["install", "trunk", "--locked"]);
        run(c)?;
    }
    let driver = chromedriver()?;
    eprintln!(
        "\nready:\n  wasm-bindgen {want}\n  {}\n  chromedriver {}",
        output("trunk", &["--version"]).unwrap_or_default(),
        driver.display()
    );
    Ok(())
}

/// Where the repo's git hooks live.
const HOOKS_DIR: &str = ".githooks";

/// `git <args>` in the repo root: trimmed stdout, or `None` if it failed.
fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .current_dir(root())
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Point git at the hooks in `.githooks/`, unless this clone already uses its own hooks path.
fn hooks() -> Result {
    if git(&["rev-parse", "--git-dir"]).is_none() {
        eprintln!("git hooks: not a git checkout, skipped");
        return Ok(());
    }
    match git(&["config", "--get", "core.hooksPath"]) {
        Some(path) if path == HOOKS_DIR => eprintln!("git hooks: installed ({HOOKS_DIR}/)"),
        Some(path) => eprintln!(
            "git hooks: core.hooksPath is already {path:?}, so it was left alone. \
             To run Basil's checks, call {HOOKS_DIR}/pre-commit from your own hook."
        ),
        None => {
            let mut c = Command::new("git");
            c.current_dir(root())
                .args(["config", "core.hooksPath", HOOKS_DIR]);
            run(c)?;
            eprintln!("git hooks: installed; each commit runs `cargo xtask precommit`");
        }
    }
    Ok(())
}

fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file(&path, name) {
                return Some(found);
            }
        } else if path.file_name().is_some_and(|n| n == name) {
            return Some(path);
        }
    }
    None
}

/// A chromedriver for the local Chrome: `$CHROMEDRIVER`, else one cached in `target/webdriver`,
/// else downloaded (matching the installed Chrome) by thirtyfour's WebDriver manager.
fn chromedriver() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("CHROMEDRIVER")
        .map(PathBuf::from)
        .filter(|p| p.exists())
    {
        return Ok(p);
    }
    let cache = root().join("target/webdriver");
    let exe = if cfg!(windows) {
        "chromedriver.exe"
    } else {
        "chromedriver"
    };
    if let Some(p) = find_file(&cache, exe) {
        return Ok(p);
    }
    eprintln!(
        "downloading a chromedriver matching the local Chrome into {} ...",
        cache.display()
    );
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    rt.block_on(async {
        use thirtyfour::prelude::*;
        let manager = thirtyfour::manager::WebDriverManager::builder()
            .match_local()
            .cache_dir(cache.clone())
            .download_timeout(Duration::from_secs(300))
            .build();
        let mut caps = DesiredCapabilities::chrome();
        caps.set_headless().map_err(|e| e.to_string())?;
        let driver = manager
            .launch(caps)
            .await
            .map_err(|e| format!("could not start Chrome: {e}"))?;
        driver.quit().await.map_err(|e| e.to_string())
    })?;
    find_file(&cache, exe).ok_or_else(|| "chromedriver download did not produce a binary".into())
}

// ---------------------------------------------------------------------------------- build

fn trunk(args: &[&str]) -> Result {
    let mut c = Command::new("trunk");
    c.current_dir(root().join("apps/viewer")).args(args);
    run(c).map_err(|e| format!("{e}\n(install trunk with `cargo xtask setup`)"))
}

fn dev(extra: &[&str]) -> Result {
    let mut args = vec!["serve"];
    args.extend_from_slice(extra);
    trunk(&args)
}

fn desktop(extra: &[&str]) -> Result {
    let mut c = cargo();
    c.args(["run", "-p", "basil-desktop", "--"]).args(extra);
    run(c)
}

fn build() -> Result {
    trunk(&["build", "--release"])?;
    package()
}

fn package() -> Result {
    let mut c = cargo();
    c.args([
        "build",
        "-p",
        "basil-wasm",
        "--target",
        "wasm32-unknown-unknown",
        "--release",
    ]);
    run(c)?;
    let out = root().join("target/npm/basil");
    let _ = std::fs::remove_dir_all(&out);
    let mut c = Command::new("wasm-bindgen");
    c.current_dir(root()).args([
        "target/wasm32-unknown-unknown/release/basil_wasm.wasm",
        "--out-dir",
        out.to_str().ok_or("target dir path is not UTF-8")?,
        "--out-name",
        "basil",
        "--target",
        "web",
        "--typescript",
    ]);
    run(c)?;
    let version = env!("CARGO_PKG_VERSION");
    let manifest = format!(
        r#"{{
  "name": "@basil/engine",
  "version": "{version}",
  "description": "Basil VDC engine: Rust compiled to WebAssembly, WebGL2 rendering, 4D scenes. Generated by wasm-bindgen.",
  "type": "module",
  "main": "basil.js",
  "types": "basil.d.ts",
  "files": ["basil.js", "basil.d.ts", "basil_bg.wasm", "basil_bg.wasm.d.ts"],
  "sideEffects": false,
  "license": "MIT OR Apache-2.0"
}}
"#
    );
    std::fs::write(out.join("package.json"), manifest).map_err(|e| e.to_string())?;
    let readme = "# @basil/engine\n\nGenerated from `crates/basil-wasm` by `cargo xtask package`.\n\n\
```js\nimport init, { Viewer, BasilEngine } from \"@basil/engine\";\nawait init();\n\
const viewer = await Viewer.create(document.querySelector(\"canvas\"));\nviewer.frameAll();\n\
viewer.on((event) => console.log(event.type));\n```\n";
    std::fs::write(out.join("README.md"), readme).map_err(|e| e.to_string())?;
    let wasm = std::fs::metadata(out.join("basil_bg.wasm")).map_or(0, |m| m.len());
    eprintln!(
        "npm package: {} ({:.1} MB wasm)",
        out.display(),
        wasm as f64 / 1_048_576.0
    );
    Ok(())
}

// ---------------------------------------------------------------------------------- test

fn test(flags: &[&str]) -> Result {
    let native = !flags.contains(&"--browser");
    let browser = !flags.contains(&"--native");
    if native {
        // The desktop app is excluded: a test build of gpui is large and slow, and its only
        // tests (key mapping) run in CI's macOS job. `cargo xtask ci` still lints it.
        let mut c = cargo();
        c.args(["test", "--workspace", "--exclude", "basil-desktop"]);
        run(c)?;
    }
    if browser {
        let driver = chromedriver()?;
        // Tier 2: wasm-bindgen tests inside headless Chrome.
        let mut c = cargo();
        c.args([
            "test",
            "-p",
            "basil-wasm",
            "--target",
            "wasm32-unknown-unknown",
        ])
        .env("CHROMEDRIVER", &driver);
        run(c)?;
        // Tier 3: WebDriver drives the real demo app.
        trunk(&["build"])?;
        let mut c = cargo();
        c.args([
            "test",
            "-p",
            "basil-viewer",
            "--test",
            "browser",
            "--",
            "--ignored",
            "--test-threads=4",
        ])
        .env("CHROMEDRIVER", &driver);
        run(c)?;
    }
    Ok(())
}

fn ci() -> Result {
    lint()?;
    test(&[])
}

// ---------------------------------------------------------------------------------- lint

/// The packages that build for wasm32.
const WASM_PACKAGES: [&str; 6] = [
    "basil-render",
    "basil-session",
    "basil-sample",
    "basil-web",
    "basil-wasm",
    "basil-viewer",
];

/// Printed under clippy's findings, for whoever (or whatever agent) reads the log next.
const LINT_HELP: &str = "\
How to fix: change the code the warnings point at; `cargo clippy --fix --allow-dirty` applies the
machine-applicable fixes. The lint policy, and why each lint is on or off, is [workspace.lints]
in Cargo.toml. If a lint is wrong for one spot, put #[expect(clippy::<lint>, reason = \"why\")]
on the smallest item that needs it. Changing the policy is a decision for its own PR, not a way
to get a change through.";

/// docs-check, fmt check, then clippy on native and wasm32 with every warning denied.
fn lint() -> Result {
    docs_check()?;
    let mut c = cargo();
    c.args(["fmt", "--all", "--check"]);
    run(c).map_err(|e| format!("{e}\nHow to fix: run `cargo fmt --all`."))?;
    clippy(&["--workspace"])?;
    let mut wasm = vec!["--target", "wasm32-unknown-unknown"];
    for p in WASM_PACKAGES {
        wasm.extend(["-p", p]);
    }
    clippy(&wasm)
}

/// `cargo clippy --all-targets <args>`. Any warning fails it (rustc's, clippy's, and cargo's own
/// such as unused dependencies), but only once every crate is checked, so one run lists them all.
fn clippy(args: &[&str]) -> Result {
    let mut c = cargo();
    c.args(["clippy", "--all-targets"])
        .args(args)
        .env("CARGO_BUILD_WARNINGS", "deny");
    run(c).map_err(|e| format!("{e}\n{LINT_HELP}"))
}

/// The git pre-commit hook (`.githooks/pre-commit`): the check the staged files need (see
/// [`Gate`]). It checks the working tree: if you staged only part of your changes, the unstaged
/// part is checked too.
fn precommit() -> Result {
    let staged = git(&["diff", "--cached", "--name-only"]).unwrap_or_default();
    let gate = Gate::for_paths(staged.lines());
    if gate == Gate::None {
        eprintln!("pre-commit: no Rust, Cargo or Markdown files staged, nothing to check");
        return Ok(());
    }
    gate.run().map_err(|e| {
        format!(
            "{e}\n\npre-commit: the commit was not made. Fix the problems above, stage the \
             fixes, and commit again."
        )
    })
}

/// The check a set of changed files needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Gate {
    /// Nothing the checks read changed.
    None,
    /// Markdown only: `docs-check`, which takes a moment.
    Docs,
    /// A file the Rust build reads: `lint`, which includes `docs-check`.
    Lint,
}

impl Gate {
    /// The gate for changes to `paths` (relative to the repo root).
    fn for_paths<'a>(paths: impl IntoIterator<Item = &'a str>) -> Self {
        let mut gate = Gate::None;
        for f in paths.into_iter().map(Path::new) {
            if f.extension().is_some_and(|x| x == "rs" || x == "toml")
                || f.ends_with("Cargo.lock")
                || f.starts_with(".cargo")
            {
                return Gate::Lint;
            }
            if f.extension().is_some_and(|x| x == "md") {
                gate = Gate::Docs;
            }
        }
        gate
    }

    /// The xtask command this gate runs.
    fn command(self) -> &'static str {
        match self {
            Gate::None => "(none)",
            Gate::Docs => "docs-check",
            Gate::Lint => "lint",
        }
    }

    fn run(self) -> Result {
        match self {
            Gate::None => Ok(()),
            Gate::Docs => docs_check(),
            Gate::Lint => lint(),
        }
    }
}

// ---------------------------------------------------------------------------------- docs

/// The most lines AGENTS.md may have: it is a map into docs/, not the docs themselves.
const AGENTS_MD_MAX_LINES: usize = 120;

/// How an ADR's `- Status:` line may start.
const ADR_STATUSES: [&str; 4] = ["Proposed", "Accepted", "Deprecated", "Superseded by"];

/// How a plan's `- Status:` line may start.
const PLAN_STATUSES: [&str; 4] = ["Draft", "Approved", "Done", "Dropped"];

const DOCS_HELP: &str = "\
How to fix: point each link at a file that exists (relative to the file the link is in), name
only invariant IDs that are in docs/invariants.md, and list every ADR in the index in
docs/decisions/README.md. The conventions are in AGENTS.md, docs/decisions/README.md and
docs/plans/README.md.";

/// Checks the docs agents rely on: every relative link resolves, every invariant ID named
/// exists, every ADR is in the index and has a status, every plan has a status, and AGENTS.md
/// stays short. Reads AGENTS.md, CLAUDE.md, README.md and everything under docs/.
fn docs_check() -> Result {
    let root = root();
    let mut files = vec![
        root.join("AGENTS.md"),
        root.join("CLAUDE.md"),
        root.join("README.md"),
    ];
    markdown_under(&root.join("docs"), &mut files);
    let invariants = std::fs::read_to_string(root.join("docs/invariants.md"))
        .map_err(|e| format!("docs/invariants.md: {e}"))?;
    let known: BTreeSet<&str> = invariant_ids(&invariants).collect();
    let prefixes: BTreeSet<&str> = known
        .iter()
        .filter_map(|id| id.split_once('-'))
        .map(|(prefix, _)| prefix)
        .collect();
    let decisions = root.join("docs/decisions");
    let adr_index = std::fs::read_to_string(decisions.join("README.md")).unwrap_or_default();
    let plans = [root.join("docs/plans/active"), root.join("docs/plans/done")];

    let mut problems = Vec::new();
    for file in &files {
        let shown = file
            .strip_prefix(&root)
            .unwrap_or(file)
            .display()
            .to_string()
            .replace('\\', "/");
        let Ok(text) = std::fs::read_to_string(file) else {
            problems.push(format!("{shown}: missing or unreadable"));
            continue;
        };
        let dir = file.parent().unwrap_or(&root);
        for (line, target) in relative_links(&text) {
            if !dir.join(target).exists() {
                problems.push(format!("{shown}:{line}: broken link `{target}`"));
            }
        }
        for (n, line) in text.lines().enumerate() {
            for id in invariant_ids(line) {
                let prefix = id.split_once('-').map_or("", |(p, _)| p);
                if prefixes.contains(prefix) && !known.contains(id) {
                    problems.push(format!(
                        "{shown}:{}: `{id}` is not an invariant in docs/invariants.md",
                        n + 1
                    ));
                }
            }
        }
        let name = file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let parent = file.parent().unwrap_or(&root);
        if parent == decisions && name.starts_with(|c: char| c.is_ascii_digit()) {
            if !adr_index.contains(&format!("({name})")) {
                problems.push(format!(
                    "{shown}: missing from the index in docs/decisions/README.md"
                ));
            }
            if !has_status(&text, &ADR_STATUSES) {
                problems.push(format!(
                    "{shown}: needs a `- Status:` line starting with one of {ADR_STATUSES:?}"
                ));
            }
        }
        if plans.iter().any(|p| p == parent) && !has_status(&text, &PLAN_STATUSES) {
            problems.push(format!(
                "{shown}: needs a `- Status:` line starting with one of {PLAN_STATUSES:?}"
            ));
        }
        if shown == "AGENTS.md" && text.lines().count() > AGENTS_MD_MAX_LINES {
            problems.push(format!(
                "AGENTS.md: {} lines, more than {AGENTS_MD_MAX_LINES}. It is a map: move details \
                 into docs/ and link to them",
                text.lines().count()
            ));
        }
    }
    if problems.is_empty() {
        eprintln!("docs-check: {} Markdown files ok", files.len());
        return Ok(());
    }
    Err(format!(
        "docs-check found {} problem(s):\n  {}\n{DOCS_HELP}",
        problems.len(),
        problems.join("\n  ")
    ))
}

/// Every `.md` file under `dir`, in a stable order.
fn markdown_under(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            markdown_under(&path, out);
        } else if path.extension().is_some_and(|x| x == "md") {
            out.push(path);
        }
    }
}

/// The relative link targets in Markdown `text`, with their line numbers: `[label](target)`
/// outside fenced code blocks, without any `#anchor`. URLs (anything with a `:`) are skipped.
fn relative_links(text: &str) -> Vec<(usize, &str)> {
    let mut links = Vec::new();
    let mut fenced = false;
    for (n, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let mut rest = line;
        while let Some((_, after)) = rest.split_once("](") {
            let end = after.find([')', ' ']).unwrap_or(after.len());
            let (target, tail) = after.split_at(end);
            rest = tail;
            let path = target.split('#').next().unwrap_or_default();
            if !path.is_empty() && !path.contains(':') {
                links.push((n + 1, path));
            }
        }
    }
    links
}

/// Words in `text` shaped like invariant IDs: 2 to 5 capital letters, a hyphen, 3 digits
/// (`CAM-001`, `TIME-002`).
fn invariant_ids(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|word| {
            word.split_once('-').is_some_and(|(prefix, number)| {
                (2..=5).contains(&prefix.len())
                    && prefix.bytes().all(|b| b.is_ascii_uppercase())
                    && number.len() == 3
                    && number.bytes().all(|b| b.is_ascii_digit())
            })
        })
}

/// Whether `text` has a `- Status:` line whose value starts with one of `allowed`.
fn has_status(text: &str, allowed: &[&str]) -> bool {
    text.lines()
        .filter_map(|l| l.strip_prefix("- Status:"))
        .any(|value| allowed.iter().any(|a| value.trim_start().starts_with(a)))
}

// ---------------------------------------------------------------------------------- agent hooks

/// Hooks for coding agents (Claude Code's are in .claude/settings.json). The agent sends the
/// event as JSON on stdin.
/// - `post-edit`: after an edit to a `.rs` file, format, so formatting never needs a round trip.
/// - `stop`: before the agent ends its turn, the check its uncommitted changes need must pass
///   (see [`Gate`]). Exit code 2 sends the findings back to the agent to fix.
fn agent_hook(args: &[&str]) -> ExitCode {
    let event = hook_event();
    match args.first().copied() {
        Some("post-edit") => {
            let path = event["tool_input"]["file_path"]
                .as_str()
                .unwrap_or_default();
            if Path::new(path).extension().is_some_and(|x| x == "rs") {
                // Quietly: a half-finished edit may not parse yet, and `lint` catches the rest.
                let _ = cargo().args(["fmt", "--all"]).output();
            }
            ExitCode::SUCCESS
        }
        Some("stop") => stop_hook(&event),
        _ => {
            eprintln!("usage: cargo xtask agent-hook <post-edit|stop>");
            ExitCode::FAILURE
        }
    }
}

/// The hook event from stdin, or `null` when there is none (run by hand).
fn hook_event() -> serde_json::Value {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() {
        return serde_json::Value::Null;
    }
    std::io::read_to_string(std::io::stdin())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn stop_hook(event: &serde_json::Value) -> ExitCode {
    // True when the agent is already continuing because this hook stopped it once.
    let second_try = event["stop_hook_active"].as_bool().unwrap_or(false);

    let status = git(&["status", "--porcelain", "--untracked-files=all"]).unwrap_or_default();
    let gate = Gate::for_paths(status.lines().filter_map(|l| l.get(3..)));
    let Err(e) = gate.run() else {
        return ExitCode::SUCCESS;
    };
    let command = gate.command();
    if second_try {
        // Don't loop on something the agent can't fix: stop and leave it to the person.
        eprintln!(
            "\nxtask: {e}\n\n`cargo xtask {command}` still fails; stopping so you can decide."
        );
        return ExitCode::FAILURE;
    }
    eprintln!(
        "\nxtask: {e}\n\n`cargo xtask {command}` fails on the uncommitted changes in this \
         checkout. If they are yours from this task, fix them before you finish. If they \
         aren't, say so and stop."
    );
    ExitCode::from(2)
}

fn bless() -> Result {
    let mut c = cargo();
    c.args([
        "test",
        "-p",
        "basil-conformance",
        "--test",
        "fixtures",
        "--test",
        "docs_in_sync",
    ])
    .env("BASIL_BLESS", "1");
    run(c)?;
    let mut c = cargo();
    c.args(["test", "-p", "basil-wasm", "--test", "typescript"])
        .env("BASIL_BLESS", "1");
    run(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_links_skip_urls_anchors_and_code_blocks() {
        let text = "See [a](docs/a.md#top) and [b](https://x.y/z).\n```\n[c](nope.md)\n```\n\
                    [d](../d.md), [e](#here)";
        assert_eq!(relative_links(text), [(1, "docs/a.md"), (5, "../d.md")]);
    }

    #[test]
    fn invariant_ids_are_capitals_hyphen_three_digits() {
        let ids: Vec<&str> =
            invariant_ids("CAM-001–004, REN-013. UTF-8, SHA-256, X-123, TIME-002").collect();
        // SHA-256 has the shape; docs-check ignores prefixes that no invariant uses.
        assert_eq!(ids, ["CAM-001", "REN-013", "SHA-256", "TIME-002"]);
    }

    #[test]
    fn status_lines() {
        assert!(has_status(
            "# T\n\n- Status: Superseded by 0009\n",
            &ADR_STATUSES
        ));
        assert!(!has_status("# T\n\nStatus: Accepted\n", &ADR_STATUSES));
        assert!(!has_status("- Status: Maybe\n", &PLAN_STATUSES));
    }

    #[test]
    fn the_gate_fits_the_change() {
        assert_eq!(Gate::for_paths(["README.md", "docs/a.md"]), Gate::Docs);
        assert_eq!(
            Gate::for_paths(["docs/a.md", "crates/x/src/lib.rs"]),
            Gate::Lint
        );
        assert_eq!(Gate::for_paths(["Cargo.lock"]), Gate::Lint);
        assert_eq!(
            Gate::for_paths([".githooks/pre-commit", "a.png"]),
            Gate::None
        );
    }
}
