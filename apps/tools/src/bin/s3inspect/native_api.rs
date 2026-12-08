use std::{collections::BTreeMap, fs, io::Write, path::Path};

use anyhow::{ensure, Context, Result};
use clap::ValueEnum;
use oh_formats::clr::{self, NativeMethod};
use serde_json::{json, Value};

use super::assemblies;

#[derive(Clone, Copy, ValueEnum)]
pub(super) enum Format {
    Md,
    Json,
}

pub(super) fn run(
    game_dir: &Path,
    format: Format,
    templates: Option<&Path>,
    output: &mut impl Write,
) -> Result<()> {
    let mut report = Vec::new();
    assemblies::visit(game_dir, |key, _, image| {
        let assembly = clr::inventory(&image.image).with_context(|| {
            format!(
                "invalid CLI metadata in {} ({key})",
                image.metadata.module_name
            )
        })?;
        report.push(assembly);
        Ok(())
    })?;
    report.sort_by(|a, b| a.name.cmp(&b.name));
    if let Some(path) = templates {
        let scriptcore = report
            .iter()
            .find(|item| item.name.eq_ignore_ascii_case("ScriptCore"))
            .context("ScriptCore is missing")?;
        write_templates(path, &scriptcore.declared_types, &scriptcore.native_methods)?;
    }
    match format {
        Format::Md => {
            writeln!(output, "# Native API inventory\n")?;
            for assembly in &report {
                let (pinvoke, internal_calls, modules) = totals(&assembly.native_methods);
                writeln!(output, "## {}\n\nP/Invoke: {pinvoke}. InternalCall: {internal_calls}. By module: {modules:?}.\n", cell(&assembly.name))?;
                writeln!(output, "| Class | Method | Module | Entry point | Signature | Marshaling |\n| --- | --- | --- | --- | --- | --- |")?;
                for method in &assembly.native_methods {
                    writeln!(
                        output,
                        "| {} | {} | {} | {} | {} | {} |",
                        cell(&method.class),
                        cell(&method.name),
                        cell(method.module.as_deref().unwrap_or("InternalCall")),
                        cell(method.entry_point.as_deref().unwrap_or("")),
                        cell(&method.signature),
                        cell(&marshaling(method))
                    )?;
                }
                writeln!(output, "\n### Base-library references\n\n| Assembly | Type | Member | Signature | CLI convention |\n| --- | --- | --- | --- | --- |")?;
                for reference in &assembly.library_references {
                    let convention = reference
                        .convention
                        .map(|value| format!("{value:#04x}"))
                        .unwrap_or_default();
                    writeln!(
                        output,
                        "| {} | {} | {} | {} | {convention} |",
                        cell(&reference.assembly),
                        cell(&reference.class),
                        cell(reference.member.as_deref().unwrap_or("")),
                        cell(reference.signature.as_deref().unwrap_or(""))
                    )?;
                }
                writeln!(output)?;
            }
        }
        Format::Json => {
            let assemblies = report.iter().map(|assembly| {
                let (pinvoke, internal_calls, modules) = totals(&assembly.native_methods);
                json!({
                    "name": assembly.name,
                    "module": assembly.module,
                    "assembly_references": assembly.references,
                    "counts": { "pinvoke": pinvoke, "internal_call": internal_calls, "by_module": modules },
                    "native_methods": assembly.native_methods.iter().map(method_json).collect::<Vec<_>>(),
                    "library_references": assembly.library_references.iter().map(|reference| json!({
                        "assembly": reference.assembly,
                        "class": reference.class,
                        "member": reference.member,
                        "signature": reference.signature,
                        "convention": reference.convention,
                    })).collect::<Vec<_>>(),
                })
            }).collect::<Vec<_>>();
            serde_json::to_writer(&mut *output, &json!({ "assemblies": assemblies }))?;
            writeln!(output)?;
        }
    }
    Ok(())
}

fn totals(methods: &[NativeMethod]) -> (usize, usize, BTreeMap<&str, usize>) {
    let mut pinvoke = 0;
    let mut internal_calls = 0;
    let mut modules = BTreeMap::new();
    for method in methods {
        if let Some(module) = &method.module {
            pinvoke += 1;
            *modules.entry(module.as_str()).or_default() += 1;
        }
        internal_calls += usize::from(method.internal_call);
    }
    (pinvoke, internal_calls, modules)
}

fn method_json(method: &NativeMethod) -> Value {
    json!({
        "class": method.class,
        "name": method.name,
        "module": method.module,
        "entry_point": method.entry_point,
        "signature": method.signature,
        "method_flags": method.method_flags,
        "implementation_flags": method.implementation_flags,
        "signature_convention": method.signature_convention,
        "pinvoke_flags": method.pinvoke_flags,
        "internal_call": method.internal_call,
        "parameters": method.parameters.iter().map(|parameter| json!({
            "sequence": parameter.sequence,
            "name": parameter.name,
            "flags": parameter.flags,
            "marshal": parameter.marshal.as_deref().map(hex),
        })).collect::<Vec<_>>(),
    })
}

fn cell(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('|', "&#124;")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn marshaling(method: &NativeMethod) -> String {
    let mut text = format!(
        "CLI sig {:#04x}, method {:#06x}, implementation {:#06x}",
        method.signature_convention, method.method_flags, method.implementation_flags
    );
    if let Some(flags) = method.pinvoke_flags {
        text.push_str(&format!(", P/Invoke {flags:#06x}"));
    }
    for parameter in &method.parameters {
        if parameter.flags != 0 || parameter.marshal.is_some() {
            text.push_str(&format!(
                ", #{} {:#06x}",
                parameter.sequence, parameter.flags
            ));
            if let Some(blob) = &parameter.marshal {
                text.push_str(&format!(" native {}", hex(blob)));
            }
        }
    }
    text
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn write_templates(
    directory: &Path,
    declared_types: &[String],
    methods: &[NativeMethod],
) -> Result<()> {
    let mut classes: BTreeMap<_, Vec<_>> = declared_types
        .iter()
        .map(|name| (name.as_str(), Vec::new()))
        .collect();
    for method in methods {
        classes
            .entry(method.class.as_str())
            .or_default()
            .push(method);
    }
    let mut filenames = BTreeMap::new();
    for class in classes.keys() {
        let name = class.strip_prefix("ScriptCore.").unwrap_or(class);
        let name = name
            .bytes()
            .map(|byte| match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'+' => {
                    char::from(byte).to_string()
                }
                _ => format!("%{byte:02X}"),
            })
            .collect::<String>();
        ensure!(
            !name.is_empty() && !matches!(name.as_str(), "." | ".."),
            "invalid template class name"
        );
        ensure!(
            filenames
                .insert(name.to_ascii_lowercase(), (*class, name))
                .is_none(),
            "template filename collision"
        );
    }
    fs::create_dir_all(directory)?;
    ensure!(
        fs::read_dir(directory)?.next().is_none(),
        "template directory must be empty"
    );
    let mut summary = fs::File::create_new(directory.join("README.md"))?;
    writeln!(
        summary,
        "# Опись классов ScriptCore\n\n| Класс | Нативные методы |\n| --- | ---: |"
    )?;
    for (class, name) in filenames.values() {
        let path = format!("{name}.md");
        let mut file = fs::File::create_new(directory.join(&path))?;
        writeln!(
            file,
            "# {}\n\n| Метод | Сигнатура |\n| --- | --- |",
            cell(class)
        )?;
        for method in &classes[class] {
            writeln!(
                file,
                "| {} | {} |",
                cell(&method.name),
                cell(&method.signature)
            )?;
        }
        writeln!(file, "\n## Назначение\n\n## Поведение\n\n## Статус")?;
        writeln!(
            summary,
            "| [{}]({}) | {} |",
            cell(class),
            path.replace('%', "%25"),
            classes[class].len()
        )?;
    }
    Ok(())
}
