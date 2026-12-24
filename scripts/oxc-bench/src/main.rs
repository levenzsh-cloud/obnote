//! oxc-bench: dual-run benchmark counterpart to ObNote's hand-written
//! TSX transpiler (`src/tsx_transpile.rs` in the main crate).
//!
//! Usage:
//!   oxc-bench <samples-dir> <out-dir>
//!
//! Transpiles every `*.tsx` file directly under `<samples-dir>`
//! (non-recursive, sorted by file name) with oxc, writing
//! `<out-dir>/<name>.js` per successful sample. The transform mirrors
//! the hand-written transpiler's contract so outputs can be compared
//! semantically:
//!
//!   - TypeScript types stripped (interfaces, aliases, annotations,
//!     generics, `as`/`satisfies`, non-null `!`, ...)
//!   - JSX classic runtime: `__h(type, props, ...children)`,
//!     fragments via `__Fragment`
//!   - ES2020 target (QuickJS baseline; newer syntax is lowered)
//!   - import/export preserved as ESM. oxc 0.164 has a
//!     `Module::CommonJS` option, but it only steers TS-specific
//!     `import =` / `export =` / namespace handling (plus a
//!     `"use strict"` insertion); there is no general ESM -> CJS
//!     transform yet ("Once we have a commonjs plugin..." in
//!     oxc_transformer's typescript/module.rs). So ESM stays ESM and
//!     the comparison harness adapts, same as it must for
//!     `export const result` samples either way.
//!
//! Timing: each sample runs the full pipeline (parse + semantic +
//! transform + codegen, fresh arena allocator per run) ROUNDS times;
//! the reported per-sample time is the median. File I/O is excluded.
//! A sample counts as `err` if parsing, semantic analysis (with
//! syntax-error checking on), or the transform reports an
//! error-severity diagnostic; errors are printed, never panicked on.
//! Exit status is 0 whenever the run completes -- a failed sample is
//! benchmark data (success rate), not a tool failure. Usage / I/O
//! setup errors exit 2.
//!
//! Output lines are tab-separated for easy parsing by the harness:
//!   ok  <name>  <median_us>us  <in_bytes>-><out_bytes>
//!   err <name>  <median_us>us  <diagnostic messages, flattened>
//!   summary ok=<n>/<total> total_median_us=<sum of medians> \
//!           wall_us=<whole run> rounds=<ROUNDS> (median per sample)

use std::ffi::OsStr;
use std::fs;
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use oxc_allocator::Allocator;
use oxc_codegen::Codegen;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;
use oxc_transformer::{JsxOptions, JsxRuntime, TransformOptions, Transformer};

/// Full-pipeline repetitions per sample; reported time is the median.
const ROUNDS: usize = 20;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 2 {
        eprintln!("usage: oxc-bench <samples-dir> <out-dir>");
        return ExitCode::from(2);
    }
    let samples_dir = PathBuf::from(&args[0]);
    let out_dir = PathBuf::from(&args[1]);

    let mut samples: Vec<PathBuf> = match fs::read_dir(&samples_dir) {
        Ok(entries) => entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension() == Some(OsStr::new("tsx")))
            .collect(),
        Err(e) => {
            eprintln!(
                "oxc-bench: cannot read samples dir {}: {e}",
                samples_dir.display()
            );
            return ExitCode::from(2);
        }
    };
    samples.sort();
    if let Err(e) = fs::create_dir_all(&out_dir) {
        eprintln!(
            "oxc-bench: cannot create out dir {}: {e}",
            out_dir.display()
        );
        return ExitCode::from(2);
    }

    let options = make_options();
    let wall_start = Instant::now();
    let mut ok_count = 0usize;
    let mut total_median = Duration::ZERO;

    for sample in &samples {
        let name = sample
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let stem = sample
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let out_path = out_dir.join(format!("{stem}.js"));

        let source = match fs::read_to_string(sample) {
            Ok(s) => s,
            Err(e) => {
                println!("err\t{name}\t0us\tread error: {e}");
                remove_stale(&out_path);
                continue;
            }
        };

        // ROUNDS full-pipeline runs; keep the first result as the
        // sample's verdict/output, median duration as its time.
        let mut durations: Vec<Duration> = Vec::with_capacity(ROUNDS);
        let mut first: Option<Result<String, String>> = None;
        for _ in 0..ROUNDS {
            let start = Instant::now();
            let result = transpile(&source, sample, &options);
            durations.push(start.elapsed());
            if let Ok(code) = &result {
                black_box(code.len());
            }
            if first.is_none() {
                first = Some(result);
            }
        }
        durations.sort();
        let median = durations[ROUNDS / 2];
        total_median += median;
        let median_us = median.as_micros();

        match first.expect("ROUNDS >= 1") {
            Ok(code) => match fs::write(&out_path, &code) {
                Ok(()) => {
                    ok_count += 1;
                    println!(
                        "ok\t{name}\t{median_us}us\t{}->{}",
                        source.len(),
                        code.len()
                    );
                }
                Err(e) => {
                    println!("err\t{name}\t{median_us}us\twrite error: {e}");
                    remove_stale(&out_path);
                }
            },
            Err(message) => {
                println!("err\t{name}\t{median_us}us\t{}", flatten(&message));
                // A stale .js from an earlier run would make the
                // harness compare against output this run never made.
                remove_stale(&out_path);
            }
        }
    }

    println!(
        "summary ok={ok_count}/{} total_median_us={} wall_us={} rounds={ROUNDS} (median per sample)",
        samples.len(),
        total_median.as_micros(),
        wall_start.elapsed().as_micros(),
    );
    ExitCode::SUCCESS
}

/// Transform options mirroring the hand-written transpiler's contract.
fn make_options() -> TransformOptions {
    // ES2020 env lowering; everything else starts from oxc defaults.
    let mut options = TransformOptions::from_target("es2020").expect("es2020 is a valid target");

    options.jsx = JsxOptions {
        runtime: JsxRuntime::Classic,
        pragma: Some("__h".to_string()),
        pragma_frag: Some("__Fragment".to_string()),
        // Defaults would add /*#__PURE__*/ annotations and
        // `Component.displayName = "..."` statements; the hand-written
        // transpiler emits neither, and displayName assignments are
        // observable side effects in a semantic comparison.
        pure: false,
        display_name_plugin: false,
        ..JsxOptions::default()
    };

    // The TS transform uses these to decide which imports are only
    // referenced by JSX (and so must not be elided as type-only).
    options.typescript.jsx_pragma = "__h".into();
    options.typescript.jsx_pragma_frag = "__Fragment".into();

    // NOTE: options.env.module stays Module::Preserve (ESM in, ESM
    // out) -- see the module docs on why CommonJS is not usable yet.
    // options.helper_loader likewise stays at oxc's default
    // (Runtime: `import ... from "@oxc-project/runtime/helpers/..."`)
    // so the benchmark shows exactly what integrating oxc would emit
    // when ES2020 lowering needs a helper (e.g. lowered decorators
    // or class fields); Inline mode is not implemented in oxc.
    options
}

/// One full oxc pipeline run: parse -> semantic -> transform -> codegen.
fn transpile(source: &str, path: &Path, options: &TransformOptions) -> Result<String, String> {
    let allocator = Allocator::default();

    let parsed = Parser::new(&allocator, source, SourceType::tsx()).parse();
    if parsed.diagnostics.has_errors() {
        return Err(join_diagnostics("parse", &parsed.diagnostics));
    }
    let mut program = parsed.program;

    // Semantic analysis produces the scoping the transformer needs
    // for correct renaming. enum_eval is required for the TS enum
    // transform to compute member values; check_syntax_error turns
    // on the early-error checks the parser deliberately offloads.
    let semantic = SemanticBuilder::new()
        .with_enum_eval(true)
        .with_check_syntax_error(true)
        .build(&program);
    if semantic.diagnostics.has_errors() {
        return Err(join_diagnostics("semantic", &semantic.diagnostics));
    }
    let scoping = semantic.semantic.into_scoping();

    let transformed =
        Transformer::new(&allocator, path, options).build_with_scoping(scoping, &mut program);
    if transformed.diagnostics.has_errors() {
        return Err(join_diagnostics("transform", &transformed.diagnostics));
    }

    Ok(Codegen::new().build(&program).code)
}

/// `stage: msg1; msg2` for the error-severity diagnostics.
/// OxcDiagnostic's Display is just the message (no line/col unless
/// rendered with source code attached), which is enough to classify
/// failures in the benchmark table.
fn join_diagnostics(stage: &str, diagnostics: &oxc_diagnostics::Diagnostics) -> String {
    let messages: Vec<String> = diagnostics.errors().map(|d| d.to_string()).collect();
    format!("{stage}: {}", messages.join("; "))
}

fn remove_stale(out_path: &Path) {
    let _ = fs::remove_file(out_path);
}

/// One physical line per sample, whatever the diagnostic contains.
fn flatten(message: &str) -> String {
    message.split_whitespace().collect::<Vec<_>>().join(" ")
}
