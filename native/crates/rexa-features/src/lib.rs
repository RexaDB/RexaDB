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
pub mod data_diff;
pub mod data_tools;
pub mod feature_lab;
pub mod lab;
pub mod lab_ui;
pub mod migrations;
pub mod monitor;
pub mod notebook;
pub mod pivot;
pub mod seed;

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
    monitor::init(cx);
    data_tools::init(cx);
    feature_lab::init(cx);
    pivot::init(cx);
    notebook::init(cx);
    migrations::init(cx);
}
