//! Port of cross-database feature areas: transfer, workflows, snapshots,
//! notes, dashboards, import/export, query advisor-free tooling.

use gpui::App;

mod notes;
mod charts;
mod dashboard;
mod advisor;
mod advisor_checks;
mod browser;
mod import_export;
pub use import_export::export_table_to_file;
mod snapshots;
mod workflows;
mod extensions;
pub mod transfer;
mod backup;

pub fn init(cx: &mut App) {
    notes::init(cx);
    dashboard::init(cx);
    advisor::init(cx);
    browser::init(cx);
    import_export::init(cx);
    snapshots::init(cx);
    workflows::init(cx);
    extensions::init(cx);
    transfer::init(cx);
    backup::init(cx);
}
