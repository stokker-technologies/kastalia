/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The child gets an owned document and its virtual files. The parent never evaluates Typst.

/* === Imports === */

use std::io::{Read, Write};
use std::process::ExitCode;
use std::time::Duration;

use kastalia_math::snippet::{Limited, run_worker};
use kastalia_typst::Files;

use crate::{Compiler, Error, Prepared, Result, Standard, Template};

/* === Constants === */

pub const WORKER_FLAG: &str = "--render-pdf";
pub const TIME_LIMIT: Duration = Duration::from_secs(30);
pub const MEMORY_LIMIT: usize = 1536 * 1024 * 1024;

#[cfg(not(test))]
static REGISTERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/* === Public Functions === */

/// Call at the start of main, before opening any graph or starting the UI.
/// Install the same global allocator as the snippet worker.
pub fn dispatch() -> Option<ExitCode> {
    #[cfg(not(test))]
    REGISTERED.store(true, std::sync::atomic::Ordering::Release);
    std::env::args_os().nth(1).is_some_and(|arg| arg == WORKER_FLAG).then(serve)
}

/* === Private Functions === */

pub(super) fn export(prepared: &Prepared, files: &Files, standard: Standard) -> Result<Vec<u8>> {
    ask(Some(prepared), files, "", standard, TIME_LIMIT)
}

pub(super) fn figure(svg: &str, standard: Standard) -> Result<Vec<u8>> {
    ask(None, &Files::new(), svg, standard, TIME_LIMIT)
}

fn ask(page: Option<&Prepared>, files: &Files, svg: &str, standard: Standard, timeout: Duration) -> Result<Vec<u8>> {
    // An Unregistered Application Would Open a Second Window Instead of a Worker.
    #[cfg(not(test))]
    if !REGISTERED.load(std::sync::atomic::Ordering::Acquire) {
        return Err(Error::Worker("call kastalia_export::worker::dispatch at startup".into()));
    }
    let executable = std::env::current_exe().map_err(|e| Error::Worker(e.to_string()))?;
    #[cfg(not(test))]
    let command = [executable, WORKER_FLAG.into()];
    #[cfg(test)]
    let command = [executable, "--exact".into(), "worker::tests::child".into(), "--nocapture".into()];
    let input = bincode::serialize(&(page, files, svg, standard)).map_err(|e| Error::Worker(e.to_string()))?;
    let output = run_worker(&command, input, timeout).map_err(|e| {
        Error::Worker(match e {
            kastalia_math::Error::Timeout => format!("stopped after {} seconds", timeout.as_secs()),
            kastalia_math::Error::Stopped => "stopped before completing the PDF".into(),
            _ => e.to_string(),
        })
    })?;
    #[cfg(test)]
    let output = output.splitn(2, |byte| *byte == 0).nth(1).unwrap_or_default().to_vec();
    bincode::deserialize(&output).map_err(|e| Error::Worker(e.to_string()))?
}

fn serve() -> ExitCode {
    Limited::arm(MEMORY_LIMIT);
    let mut input = Vec::new();
    if std::io::stdin().read_to_end(&mut input).is_err() {
        return ExitCode::FAILURE;
    }
    let Ok((page, files, svg, standard)) = bincode::deserialize::<(Option<Prepared>, Files, String, Standard)>(&input) else {
        return ExitCode::FAILURE;
    };
    drop(input);
    let compiler = Compiler::new();
    let answer = match page {
        Some(page) => compiler.export(&page, &Template { files }, standard),
        None => compiler.figure(&svg, standard),
    };
    let mut out = std::io::stdout().lock();
    if bincode::serialize_into(&mut out, &answer).is_err() || out.flush().is_err() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libraries_and_template() {
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        let graph = tmp.path().join("graph");
        std::fs::create_dir(&user).unwrap();
        std::fs::create_dir(&graph).unwrap();
        std::fs::write(user.join("lib.typ"), "#let one() = 1\n#let two() = 0").unwrap();
        std::fs::write(graph.join("lib.typ"), "#let two() = 2").unwrap();
        std::fs::write(user.join("template.typ"), "#let template(title: none, properties: (), body) = panic()").unwrap();
        let template = graph.join("template.typ");
        std::fs::write(&template, "#let template(title: none, properties: (), body) = body").unwrap();
        let mut page = Prepared {
            document: crate::Document {
                source: "#import \"/kastalia.typ\": *\n#import \"/template.typ\": *\n#show: template\n#assert(one() + two() == 3)\nOK"
                    .into(),
                ..crate::Document::default()
            },
            images: Vec::new(),
        };
        let load = || kastalia_typst::Project::load(&user, &graph).unwrap();
        let project = load();
        let pdf = crate::Exporter::new().export_project(&page, &project, Standard::Pdf).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        std::fs::write(template, "#let x = { let n = 0; while n >= 0 { n += 1 } }").unwrap();
        let error = ask(Some(&page), load().files(), "", Standard::Pdf, Duration::from_secs(2)).unwrap_err();
        assert!(matches!(error, Error::Worker(_) | Error::Typst(_)));
        page.document.source.push_str(" still alive");
        assert!(crate::Exporter::new().export_project(&page, &project, Standard::Pdf).is_ok());
    }

    #[test]
    fn child() {
        if std::env::var_os("KASTALIA_TYPST_CHILD").is_some() {
            std::io::stdout().write_all(&[0]).unwrap();
            std::process::exit(if serve() == ExitCode::SUCCESS { 0 } else { 1 });
        }
    }
}
