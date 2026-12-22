//! Where generated C# tests go. An SDK project compiles every `.cs` file beneath its folder,
//! so tests written beside a proof become part of the library it is about, which no longer
//! builds unless it references xUnit. F# compiles only the files a project lists.
//! Implements [VERIFY-UI-GENERATE-TESTS].

use std::path::{Path, PathBuf};

use lspkit_server::verify::VerifyError;
use lspkit_server::verify::wire::{GenerateTestsParams, TargetLanguage};

use crate::nuget::parse::read_package_items;
use crate::paths;

/// `params` with the tests somewhere they compile, or why there is nowhere.
pub fn place(params: GenerateTestsParams, root: &Path) -> Result<GenerateTestsParams, VerifyError> {
    if params.target_language != TargetLanguage::CSharp {
        return Ok(params);
    }
    let chosen = params.output_path.as_deref().map(str::trim);
    let chosen = chosen.filter(|path| !path.is_empty());
    let wanted = root.join(chosen.unwrap_or(&params.file_path));
    let Some(library) = paths::directory_of(wanted).and_then(|folder| broken_by(&folder, root))
    else {
        return Ok(params);
    };
    let home = match chosen {
        Some(_) => None,
        None => test_folder(&library, root),
    };
    let stem = paths::file_stem_of(&params.file_path);
    let (Some(home), Some(stem)) = (home, stem) else {
        return Err(VerifyError::Other(refusal(&library)));
    };
    let output = home.join(format!("{stem}Tests.cs"));
    Ok(GenerateTestsParams {
        output_path: Some(output.to_string_lossy().into_owned()),
        ..params
    })
}

/// What the user is told when no project can hold the tests.
fn refusal(library: &Path) -> String {
    let name = paths::file_name_of(library).unwrap_or_default();
    format!(
        "{name} does not reference xUnit, so C# tests inside it would break its build. \
         Add an xUnit test project that references {name}, then generate the tests again"
    )
}

/// The nearest project that would compile a `.cs` file in `folder` without having xUnit.
fn broken_by(folder: &Path, root: &Path) -> Option<PathBuf> {
    let folder = paths::canonical_buf(folder)?;
    let root = paths::canonical_buf(root)?;
    folder
        .ancestors()
        .take_while(|above| paths::path_within(&root.to_string_lossy(), &above.to_string_lossy()))
        .flat_map(projects_in)
        .find(|project| !references_xunit(project))
}

/// The C# projects directly in `folder`, in name order.
fn projects_in(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut projects: Vec<_> = entries
        .map(|entry| entry.path())
        .filter(|path| paths::has_extension(path, &["csproj"]))
        .collect();
    projects.sort();
    projects
}

/// The folder of the first xUnit project that references `library` and whose tests no
/// other project compiles.
fn test_folder(library: &Path, root: &Path) -> Option<PathBuf> {
    paths::folder_project_files(&root.to_string_lossy())?
        .into_values()
        .filter(|project| paths::has_extension(project, &["csproj"]))
        .filter(|project| references_xunit(project) && references(project, library))
        .filter_map(paths::directory_of)
        .find(|folder| broken_by(folder, root).is_none())
}

/// Whether `project` has a project reference to `library`.
fn references(project: &Path, library: &Path) -> bool {
    let folder = paths::directory_of(project).unwrap_or_default();
    items(project, "ProjectReference")
        .iter()
        .filter_map(|include| paths::canonical_buf(&folder.join(paths::slashed(include))))
        .any(|target| paths::same_native_path(&target, library))
}

/// Whether `project`, or a build file it inherits, references xUnit.
fn references_xunit(project: &Path) -> bool {
    let folder = paths::directory_of(project).unwrap_or_default();
    let inherited = paths::project_ambient_inputs(&folder)
        .filter(|file| paths::has_extension(file, &["props", "targets"]) && file.is_file());
    std::iter::once(project.to_path_buf())
        .chain(inherited)
        .flat_map(|file| items(&file, "PackageReference"))
        .any(|package| is_xunit(&package))
}

/// Whether `package` brings xUnit's `Fact` and `Assert`. `NuGet` IDs ignore case.
fn is_xunit(package: &str) -> bool {
    ["xunit", "xunit.v3", "xunit.v3.mtp-v1", "xunit.v3.mtp-v2"]
        .iter()
        .any(|id| package.eq_ignore_ascii_case(id))
}

/// What every `tag` item of the `MSBuild` file `file` includes.
fn items(file: &Path, tag: &str) -> Vec<String> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let items = read_package_items(&text, tag).into_iter();
    items.map(|item| item.id).collect()
}

#[cfg(test)]
#[path = "generated_tests_tests.rs"]
mod tests;
