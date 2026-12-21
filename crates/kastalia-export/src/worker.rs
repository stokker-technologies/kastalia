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

use crate::{Compiler, Error, Pdf, Prepared, Result, Standard, Template};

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

pub(super) fn export(prepared: &Prepared, files: &Files, entry: Option<&str>, standard: Standard) -> Result<Pdf> {
    ask(Some((prepared, entry)), files, "", standard, TIME_LIMIT)
}

pub(super) fn figure(svg: &str, standard: Standard) -> Result<Vec<u8>> {
    ask(None, &Files::new(), svg, standard, TIME_LIMIT).map(|pdf| pdf.bytes)
}

fn ask(page: Option<(&Prepared, Option<&str>)>, files: &Files, svg: &str, standard: Standard, timeout: Duration) -> Result<Pdf> {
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
    let Ok((page, files, svg, standard)) = bincode::deserialize::<(Option<(Prepared, Option<String>)>, Files, String, Standard)>(&input)
    else {
        return ExitCode::FAILURE;
    };
    drop(input);
    let compiler = Compiler::new();
    let answer = match page {
        Some((page, entry)) => compiler.export(&page, &Template { files }, entry.as_deref(), standard),
        None => compiler.figure(&svg, standard).map(|bytes| Pdf { bytes, problems: Vec::new() }),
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
    fn optional_card_module() {
        let tmp = tempfile::tempdir().unwrap();
        let graph = tmp.path();
        std::fs::write(graph.join("lib.typ"), "#let basic = 42").unwrap();
        let page = Prepared {
            document: crate::Document {
                source: "#import \"/kastalia.typ\": *\n#show: template\n#assert(basic == 42)\nOK".into(),
                ..crate::Document::default()
            },
            images: Vec::new(),
        };
        for module in ["#panic()", kastalia_typst::ANKI_STARTER] {
            std::fs::write(graph.join("anki.typ"), module).unwrap();
            let project = kastalia_typst::Project::load(&graph.join("user"), graph).unwrap();
            let pdf = crate::Exporter::new().export_project(&page, &project, None, Standard::Pdf).unwrap();
            assert!(pdf.starts_with(b"%PDF-"));
        }
    }

    #[test]
    fn libraries_and_template() {
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        let graph = tmp.path().join("graph");
        std::fs::create_dir(&user).unwrap();
        std::fs::create_dir(&graph).unwrap();
        std::fs::write(user.join("lib.typ"), "#let one() = 1\n#let two() = 0").unwrap();
        std::fs::write(graph.join("lib.typ"), "#let two() = 2\n#import \"anki.typ\": basic").unwrap();
        std::fs::write(graph.join("anki.typ"), kastalia_typst::ANKI_STARTER).unwrap();
        std::fs::write(user.join("template.typ"), "#let template(title: none, properties: (), body) = panic()").unwrap();
        let template = graph.join("template.typ");
        std::fs::write(&template, "#let template(title: none, properties: (), body) = body").unwrap();
        let mut page = Prepared {
            document: crate::Document {
                source: "#import \"/kastalia.typ\": *\n#show: template\n#assert(one() + two() == 3)\n#basic[one][two]".into(),
                ..crate::Document::default()
            },
            images: Vec::new(),
        };
        let load = || kastalia_typst::Project::load(&user, &graph).unwrap();
        let project = load();
        let pdf = crate::Exporter::new().export_project(&page, &project, None, Standard::Pdf).unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        std::fs::write(template, "#let x = { let n = 0; while n >= 0 { n += 1 } }").unwrap();
        let error = ask(Some((&page, Some("template.typ"))), load().files(), "", Standard::Pdf, Duration::from_secs(2)).unwrap_err();
        assert!(matches!(error, Error::Worker(_) | Error::Typst(_)));
        page.document.source.push_str(" still alive");
        assert!(crate::Exporter::new().export_project(&page, &project, None, Standard::Pdf).is_ok());
    }

    #[test]
    fn page_choice_imports_the_actual_entry_and_its_siblings() {
        let tmp = tempfile::tempdir().unwrap();
        let user = tmp.path().join("user");
        let graph = tmp.path().join("graph");
        let folder = "templates/Letter";
        std::fs::create_dir_all(user.join(folder)).unwrap();
        std::fs::create_dir_all(graph.join(folder)).unwrap();
        std::fs::write(graph.join("template.typ"), "#panic(\"root template\")").unwrap();
        std::fs::write(user.join("templates/Plain.typ"), "#let selected = 1").unwrap();
        std::fs::write(
            user.join("templates/Letter/template.typ"),
            "#import \"module.typ\": value\n#assert(read(\"data.txt\") == \"paper\")\n#let selected = value",
        )
        .unwrap();
        std::fs::write(user.join("templates/Letter/module.typ"), "#let value = 0").unwrap();
        std::fs::write(graph.join("templates/Letter/module.typ"), "#let value = 2").unwrap();
        std::fs::write(user.join("templates/Letter/data.txt"), "paper").unwrap();
        let project = kastalia_typst::Project::load(&user, &graph).unwrap();
        let export = |choice, body: &str| {
            let page = Prepared {
                document: crate::Document {
                    source: format!("#import \"/kastalia.typ\": *\n{body}\nOK"),
                    ..crate::Document::default()
                },
                images: Vec::new(),
            };
            crate::Exporter::new().export_project(&page, &project, choice, Standard::Pdf)
        };
        assert!(export(None, "").unwrap_err().to_string().contains("root template"));
        assert!(export(Some(kastalia_domain::layout::BUILT_IN_TEMPLATE), "#show: template").unwrap().starts_with(b"%PDF-"));
        assert!(export(Some("Plain"), "#assert(selected == 1)").is_ok());
        export(Some("Letter"), "#assert(selected == 2)").unwrap();
        assert!(matches!(export(Some("Missing"),""), Err(Error::Template(message)) if message.contains("Missing")));
    }

    #[test]
    fn child() {
        if std::env::var_os("KASTALIA_TYPST_CHILD").is_some() {
            std::io::stdout().write_all(&[0]).unwrap();
            std::process::exit(if serve() == ExitCode::SUCCESS { 0 } else { 1 });
        }
    }
}
