//! Detecting which compiler languages (`[csharp, fsharp]`) a workspace target
//! holds before spawning any sidecar process. Implements
//! [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH] and [SCRIPT-ROUTE-LAZY].

use std::path::Path;

use quick_xml::{events::Event, Reader};

use crate::nuget::parse::attribute_value;
use crate::paths::{
    has_extension, is_csharp_diagnostic_input, is_fsharp_diagnostic_input, slashed,
};
use crate::source_walk::visit_files;
use crate::workspace_targets::is_solution;

/// Whether `target` (a folder, solution, project, or source file) holds C# and
/// F# projects or sources, in `[csharp, fsharp]` order.
pub(crate) fn workspace_languages(target: &Path) -> [bool; 2] {
    if target.is_file() {
        return file_languages(target);
    }
    let (mut csharp, mut fsharp) = (false, false);
    if target.is_dir() {
        let _completed = visit_files(target, &mut |file| {
            let [cs, fs] = file_languages(file);
            csharp |= cs;
            fsharp |= fs;
            !(csharp && fsharp)
        });
    }
    [csharp, fsharp]
}

/// Which compiler languages one file belongs to or lists.
fn file_languages(path: &Path) -> [bool; 2] {
    if is_csharp_diagnostic_input(path) {
        [true, false]
    } else if is_fsharp_diagnostic_input(path) {
        [false, true]
    } else if is_solution(path) {
        solution_languages(path)
    } else {
        [false, false]
    }
}

/// Which compiler languages the projects listed in `solution` belong to.
fn solution_languages(solution: &Path) -> [bool; 2] {
    let Ok(text) = std::fs::read_to_string(solution) else {
        return [false, false];
    };
    let projects = if has_extension(solution, &["slnx"]) {
        slnx_projects(&text)
    } else {
        sln_projects(&text)
    };
    projects
        .iter()
        .fold([false, false], |[csharp, fsharp], raw| {
            let normalized = slashed(raw);
            let path = Path::new(&normalized);
            [
                csharp || has_extension(path, &["csproj"]),
                fsharp || has_extension(path, &["fsproj"]),
            ]
        })
}

/// Project `Path` attributes declared in an XML `.slnx` solution file.
fn slnx_projects(text: &str) -> Vec<String> {
    let mut reader = Reader::from_str(text);
    let mut projects = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(element) | Event::Empty(element))
                if element.local_name().as_ref() == b"Project" =>
            {
                if let Ok(Some(path)) = attribute_value(&element, "Path", reader.decoder()) {
                    projects.push(path);
                }
            }
            Ok(Event::Eof) | Err(_) => return projects,
            Ok(_) => {}
        }
    }
}

/// Project relative paths declared in a classic `.sln` solution file.
fn sln_projects(text: &str) -> Vec<String> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .filter_map(sln_project_path)
        .collect()
}

/// The second quoted literal of one `Project(...) = "Name", "Path", "{Guid}"` line.
fn sln_project_path(line: &str) -> Option<String> {
    let (_, rhs) = line
        .trim_start()
        .strip_prefix("Project(")?
        .split_once('=')?;
    quoted_fields(rhs).into_iter().nth(1)
}

/// The double-quoted string literals in `text`, in appearance order.
fn quoted_fields(text: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = None::<String>;
    for ch in text.chars() {
        match (ch, current.as_mut()) {
            ('"', Some(_)) => fields.extend(current.take()),
            ('"', None) => current = Some(String::new()),
            (_, Some(buf)) => buf.push(ch),
            (_, None) => {}
        }
    }
    fields
}

#[cfg(test)]
#[path = "languages_tests.rs"]
mod tests;
