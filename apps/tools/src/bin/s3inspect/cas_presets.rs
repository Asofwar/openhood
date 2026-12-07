use std::io::Write;

use anyhow::Result;
use oh_assets::preset_audit::{self, Issue};
use oh_formats::types;
use oh_vfs::Vfs;

pub(super) fn run(vfs: &Vfs, issues: bool, output: &mut impl Write) -> Result<()> {
    writeln!(
        output,
        "TGI\tType\tVersion\tRead\tComplete\tDependencies\tMissing\tUnreadable\tStructure"
    )?;
    for report in preset_audit::presets(vfs) {
        let format = types::name(report.key.type_id).unwrap_or("-");
        let version = report
            .version
            .map_or_else(|| "-".into(), |version| format!("{version:#x}"));
        let mut missing = 0;
        let mut unreadable = 0;
        let mut structure = 0;
        for problem in &report.problems {
            let reason = match &problem.issue {
                Issue::Missing => {
                    missing += 1;
                    "missing key"
                }
                Issue::Unreadable => {
                    unreadable += 1;
                    "unreadable entry"
                }
                Issue::Structure(reason) => {
                    structure += 1;
                    reason
                }
            };
            if issues {
                eprintln!("{}\t{}\t{reason}", report.key, problem.key);
            }
        }
        writeln!(
            output,
            "{}\t{format}\t{version}\t{}\t{}\t{}\t{missing}\t{unreadable}\t{structure}",
            report.key,
            report.read,
            report.is_complete(),
            report.dependencies,
        )?;
    }
    Ok(())
}
