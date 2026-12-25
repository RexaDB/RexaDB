//! Port of components/studio/import-export-view.tsx (+ the `handleExportDatabaseBundle` /
//! `handleImportDatabaseBundle` callbacks of hooks/use-studio.ts and
//! `exportDatabaseBundle` / `importDatabaseBundle` of lib/db/export-helpers.ts).
//!
//! Native-only extra: opened with `{table, schema, format}` params it exports a single
//! table (the grid toolbar's export menu routes here).

mod mongo;

use gpui::{div, percentage, prelude::*, px, Animation, AnimationExt, App, AppContext, AsyncApp, Context, FontWeight, Hsla, WeakEntity, Window};
use gpui_component::scroll::ScrollableElement;
use rexa_core::{runtime, Registry, Session, StudioEvent, TabSpec};
use rexa_drivers::{Dialect, Kind, QueryResult, TableRef, TypeCategory};
use std::collections::HashSet;
use rexa_ui::widgets::Icon;
use rexa_ui::{tw, with_alpha, ActiveTokens, Button, ButtonSize, IconName, Tw};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// `importExportProgress` of use-studio.
#[derive(Clone)]
struct Progress {
    title: String,
    steps: [&'static str; 3],
    current_step: usize,
}

pub struct ImportExport {
    session: Arc<Session>,
    table_export: Option<(String, String, String)>,
    import_format: &'static str,
    file: Option<PathBuf>,
    progress: Option<Progress>,
    busy: bool,
}

fn set_step(this: &WeakEntity<ImportExport>, step: usize, cx: &mut AsyncApp) {
    this.update(cx, |this, cx| {
        if let Some(p) = this.progress.as_mut() {
            p.current_step = step;
        }
        cx.notify();
    })
    .ok();
}

async fn save_export(content: Vec<u8>, suggested: &str, cx: &AsyncApp) -> anyhow::Result<Option<PathBuf>> {
    let directory = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Downloads"))
        .unwrap_or_default();
    let prompt = cx.update(|cx| cx.prompt_for_new_path(&directory, Some(suggested)));
    match prompt.await {
        Ok(Ok(Some(path))) => runtime::spawn(async move {
            tokio::task::spawn_blocking(move || {
                std::fs::write(&path, content)
                    .map_err(|error| anyhow::anyhow!("Could not save {}: {error}", path.display()))?;
                Ok(Some(path))
            })
            .await?
        })
        .await,
        Ok(Ok(None)) | Err(_) => Ok(None),
        Ok(Err(error)) => Err(anyhow::anyhow!("Could not open save dialog: {error:#}")),
    }
}

fn export_toast(toast: rexa_ui::Toast, path: PathBuf) -> rexa_ui::Toast {
    let display_path = path.display().to_string();
    toast
        .description(display_path.clone())
        .duration(Duration::from_secs(10))
        .action("Copy path", move |_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(display_path.clone()));
        })
}

/// The connection's masking rules when they apply to exports.
fn export_mask(session: &Session) -> rexa_store::masking::MaskConfig {
    let cfg = rexa_store::masking::load(session.connection.id);
    if cfg.apply_to_exports {
        (*cfg).clone()
    } else {
        rexa_store::masking::MaskConfig::default()
    }
}

/// Export directly from a table's sidebar menu.
pub fn export_table_to_file(session: Arc<Session>, schema: String, table: String, format: &'static str, cx: &mut App) {
    let toast_id = rexa_ui::Toast::loading(format!("Exporting {table}…")).show(cx);
    cx.spawn(async move |cx| {
        let filename = table.replace(['/', '\\', ':'], "_");
        let suggested = format!("{filename}.{format}");
        let mask = export_mask(&session);
        let generated = runtime::spawn(async move { export_table(session.driver.clone(), &schema, &table, format, &mask).await }).await;
        let saved = match generated {
            Ok(content) => save_export(content, &suggested, cx).await,
            Err(error) => Err(error),
        };
        cx.update(|cx| {
            match saved {
                Ok(Some(path)) => {
                    export_toast(rexa_ui::Toast::success("Table exported"), path).id(toast_id).show(cx);
                }
                Ok(None) => rexa_ui::toast::dismiss(toast_id, cx),
                Err(error) => {
                    rexa_ui::Toast::error("Export failed").description(format!("{error:#}")).id(toast_id).show(cx);
                }
            }
        });
    }).detach();
}

impl ImportExport {
    fn new(session: Arc<Session>, params: &Value) -> Self {
        let table_export = params.get("table").and_then(Value::as_str).map(|table| {
            (
                params.get("schema").and_then(Value::as_str).unwrap_or_default().to_string(),
                table.to_string(),
                params.get("format").and_then(Value::as_str).unwrap_or("csv").to_string(),
            )
        });
        Self { session, table_export, import_format: "sql", file: None, progress: None, busy: false }
    }

    fn export(&mut self, format: &'static str, cx: &mut Context<Self>) {
        let driver = self.session.driver.clone();
        let connection = self.session.connection.clone();
        let table_export = self.table_export.clone();
        let mask = export_mask(&self.session);
        if table_export.is_none() && !driver.kind().is_postgres_catalog() {
            // exportDatabaseBundle is Postgres-only.
            rexa_ui::toast::error("Database bundle export is currently supported only for PostgreSQL connections.", cx);
            return;
        }
        self.busy = true;
        self.progress = Some(Progress {
            title: format!("Exporting {}", format.to_uppercase()),
            steps: ["Preparing export", "Generating bundle", "Downloading file"],
            current_step: 0,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            set_step(&this, 1, cx);
            let generated = runtime::spawn(async move {
                if let Some((schema, table, _)) = table_export {
                    return export_table(driver, &schema, &table, format, &mask)
                        .await
                        .map(|content| (content, Vec::new()));
                }
                let snapshot = super::snapshots::create_snapshot_file(
                    driver,
                    None,
                    connection.connection_string.clone(),
                    "export".into(),
                    None,
                )
                .await?;
                let warnings = snapshot["meta"]["warnings"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|warning| {
                        let table = warning.get("table").and_then(Value::as_str);
                        let message = warning.get("message").and_then(Value::as_str)?;
                        Some(match table {
                            Some(table) => format!("{table}: {message}"),
                            None => message.to_string(),
                        })
                    })
                    .collect::<Vec<_>>();
                let schema = snapshot.get("schemaSQL").and_then(Value::as_str).unwrap_or_default();
                let data = snapshot.get("dataSQL").and_then(Value::as_str).unwrap_or_default();
                build_bundle(schema, data, format).map(|content| (content.into_bytes(), warnings))
            })
            .await
            .map_err(|e| anyhow::anyhow!("{e:#}"));
            let (content, warnings) = match generated {
                Ok(content) => content,
                Err(error) => {
                    this.update(cx, |this, cx| {
                        let message = error.to_string();
                        rexa_ui::toast::error(if message.is_empty() { "Failed to export database".to_string() } else { message }, cx);
                        this.busy = false;
                        this.progress = None;
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            set_step(&this, 2, cx);
            // `link.download = rexa-db-export-<ms>.<format>` → a save dialog into ~/Downloads.
            let suggested = format!("rexa-db-export-{}.{}", chrono::Utc::now().timestamp_millis(), format);
            let saved = save_export(content, &suggested, cx).await;
            this.update(cx, |this, cx| {
                match saved {
                    Ok(Some(path)) => {
                        let title = format!("Database exported as {}", format.to_uppercase());
                        let toast = if warnings.is_empty() {
                            rexa_ui::Toast::success(title)
                        } else {
                            let detail: String = warnings.join(", ").chars().take(400).collect();
                            rexa_ui::Toast::warning(format!("{title} with {} warning(s). {detail}", warnings.len()))
                        };
                        export_toast(toast, path).show(cx);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        rexa_ui::toast::error(format!("{error:#}"), cx);
                    }
                }
                this.busy = false;
                this.progress = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `<Input type="file">`: native file picker.
    fn choose_file(&mut self, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = prompt.await {
                this.update(cx, |this, cx| {
                    this.file = paths.into_iter().next();
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.file.clone() else { return };
        let format = self.import_format;
        let confirm = rexa_ui::confirm(
            rexa_ui::ConfirmOptions::destructive("Import will replace current database")
                .description("This will drop existing schemas/data and rebuild from the backup file. Continue?")
                .confirm_text("Import and Recreate"),
            cx,
        );
        let driver = self.session.driver.clone();
        let connection_string = self.session.connection.connection_string.clone();
        cx.spawn(async move |this, cx| {
            if !confirm.await {
                return;
            }
            this.update(cx, |this, cx| {
                this.busy = true;
                this.progress = Some(Progress {
                    title: format!("Importing {}", format.to_uppercase()),
                    steps: ["Reading file", "Applying backup", "Refreshing workspace"],
                    current_step: 0,
                });
                cx.notify();
            })
            .ok();
            let content = runtime::spawn(async move { anyhow::Ok(tokio::task::spawn_blocking(move || std::fs::read_to_string(path)).await??) })
                .await
                .map_err(|e| anyhow::anyhow!("{e:#}"));
            set_step(&this, 1, cx);
            let applied = match content {
                Ok(content) => runtime::spawn(async move {
                    if !driver.kind().is_postgres_catalog() {
                        anyhow::bail!("Database bundle import is currently supported only for PostgreSQL connections.");
                    }
                    let (schema_sql, data_sql) = parse_bundle(&content, format)?;
                    if schema_sql.trim().is_empty() && data_sql.as_deref().unwrap_or_default().trim().is_empty() {
                        anyhow::bail!("Import file does not contain a valid SQL payload.");
                    }
                    let noop = |_: &str, _: usize, _: usize, _: &str| {};
                    let (warnings, skipped_rows) = super::transfer::apply::reset_and_apply_sql(
                        &driver,
                        &connection_string,
                        &schema_sql,
                        data_sql.as_deref(),
                        &noop,
                    )
                    .await?;
                    anyhow::Ok((warnings, skipped_rows))
                })
                .await
                .map_err(|e| anyhow::anyhow!("{e:#}")),
                Err(e) => Err(e),
            };
            let committed = applied.is_ok();
            if committed {
                set_step(&this, 2, cx);
                // loadInitialDataWithConn → the explorer and open tabs reload,
                // even when some rows were skipped and the user sees a warning.
                cx.update(|cx| rexa_core::emit_studio(StudioEvent::SchemaChanged, cx));
            }
            this.update(cx, |this, cx| {
                match applied {
                    Ok((warnings, skipped_rows)) if skipped_rows == 0 && warnings.is_empty() => {
                        rexa_ui::toast::success("Database imported successfully", cx);
                    }
                    Ok((warnings, skipped_rows)) => {
                        let mut message = if skipped_rows > 0 {
                            format!("Import completed with {skipped_rows} skipped row(s); the database may be incomplete.")
                        } else {
                            "Import completed with warnings; review the database before using it.".to_string()
                        };
                        if !warnings.is_empty() {
                            let shown = warnings.iter().take(3).cloned().collect::<Vec<_>>().join(" ");
                            message.push(' ');
                            message.push_str(&shown);
                            if warnings.len() > 3 {
                                message.push_str(&format!(" (+{} more)", warnings.len() - 3));
                            }
                        }
                        rexa_ui::toast::error(message, cx);
                    }
                    Err(error) => {
                        let message = error.to_string();
                        rexa_ui::toast::error(if message.is_empty() { "Failed to import database".into() } else { message }, cx);
                    }
                }
                this.busy = false;
                this.progress = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// The SQL / JSON / CSV bundle bodies of `exportDatabaseBundle`.
fn build_bundle(schema: &str, data: &str, format: &str) -> anyhow::Result<String> {
    let full_sql = format!("{schema}\n{data}");
    let generated_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    Ok(match format {
        "sql" => full_sql,
        "json" => serde_json::to_string_pretty(&json!({
            "format": "rexa-db-export-v1",
            "generatedAt": generated_at,
            "schemaSql": schema,
            "dataSql": data,
            "fullSql": full_sql,
        }))?,
        "csv" => {
            use base64::Engine;
            [
                "section,key,value".to_string(),
                format!("meta,format,{}", csv_cell("rexa-db-export-v1")),
                format!("meta,generated_at,{}", csv_cell(&generated_at)),
                format!("payload,full_sql_base64,{}", csv_cell(&base64::engine::general_purpose::STANDARD.encode(full_sql))),
            ]
            .join("\n")
        }
        _ => anyhow::bail!("Unsupported export format."),
    })
}

/// `importDatabaseBundle`'s payload extraction for the selected import format.
/// Returns the schema statements separately from the row `INSERT`s so the
/// restore can apply the data after the full schema (and order it by foreign
/// keys) instead of interleaving it with structural statements.
fn parse_bundle(content: &str, format: &str) -> anyhow::Result<(String, Option<String>)> {
    match format {
        "sql" => Ok(split_bundle_payload(content)),
        "json" => {
            let value: Value = serde_json::from_str(content)?;
            if let Some(sql) = value.get("fullSql").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                return Ok(split_bundle_payload(sql));
            }
            let schema = value.get("schemaSql").and_then(Value::as_str).unwrap_or_default();
            let data = value.get("dataSql").and_then(Value::as_str).unwrap_or_default();
            Ok((schema.to_string(), (!data.trim().is_empty()).then(|| data.to_string())))
        }
        _ => {
            use base64::Engine;
            for line in content.replace("\r\n", "\n").split('\n') {
                if line.is_empty() || line.starts_with("section,") {
                    continue;
                }
                let cells = parse_csv_line(line);
                if cells.len() >= 3 && cells[0] == "payload" && cells[1] == "full_sql_base64" {
                    let payload = cells[2..].join(",");
                    let bytes = base64::engine::general_purpose::STANDARD.decode(payload.trim()).unwrap_or_default();
                    return Ok(split_bundle_payload(&String::from_utf8_lossy(&bytes)));
                }
            }
            Ok((String::new(), None))
        }
    }
}

/// Split the schema statements from the row data. Bundles created by the app
/// carry `-- Data for <schema>.<table>` markers; older or hand-written SQL is
/// split by classifying `INSERT` statements.
fn split_bundle_payload(full_sql: &str) -> (String, Option<String>) {
    if let Some(offset) = first_data_marker(full_sql) {
        let schema = full_sql[..offset].trim_end().to_string();
        let data = full_sql[offset..].trim_start();
        return (schema, (!data.is_empty()).then(|| data.to_string()));
    }
    let mut schema = Vec::new();
    let mut data = Vec::new();
    for statement in super::transfer::sql::split_sql_statements(full_sql) {
        let executable = super::transfer::sql::strip_comment_lines(&statement);
        if executable.is_empty() {
            continue;
        }
        if is_insert_statement(&executable) {
            data.push(statement);
        } else {
            schema.push(statement);
        }
    }
    let join = |statements: Vec<String>| {
        statements
            .into_iter()
            .map(|statement| if statement.trim_end().ends_with(';') { statement } else { format!("{statement};") })
            .collect::<Vec<_>>()
            .join("\n")
    };
    (join(schema), (!data.is_empty()).then(|| join(data)))
}

fn first_data_marker(sql: &str) -> Option<usize> {
    let mut offset = 0;
    for line in sql.split_inclusive('\n') {
        if line.trim_start().starts_with("-- Data for ") {
            return Some(offset);
        }
        offset += line.len();
    }
    None
}

fn is_insert_statement(sql: &str) -> bool {
    let trimmed = sql.trim_start();
    trimmed
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("INSERT"))
        && trimmed[6..].starts_with(char::is_whitespace)
}

/// `parseCsvLine` of export-helpers.
fn parse_csv_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    out.push(current);
    out
}

fn spin(id: &'static str, size: f32, color: Hsla) -> impl IntoElement {
    Icon::new(IconName::LoaderCircle)
        .size(px(size))
        .text_color(color)
        .with_animation(id, Animation::new(Duration::from_secs(1)).repeat(), |i, t| i.rotate(percentage(t)))
}

/// `<Label className="text-xs">`: text-xs leading-none font-medium.
fn small_label(text: &'static str) -> impl IntoElement {
    div().text_size(px(12.)).line_height(px(12.)).font_weight(FontWeight::MEDIUM).child(text)
}

impl Render for ImportExport {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let secondary = t.var_or("--secondary", t.muted);
        // `space-y-* border border-border rounded-lg p-5 bg-secondary/20`
        let section = |gap: f32| div().flex().flex_col().gap(px(gap)).rounded(px(10.)).border_1().border_color(t.border).bg(with_alpha(secondary, 0.2)).p_5();
        let heading = |icon: IconName, color: &str, text: String| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(Icon::new(icon).size(px(16.)).text_color(tw(color)))
                .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child(text))
        };
        let busy = self.busy;

        let progress = self.progress.clone().filter(|_| busy).map(|progress| {
            section(12.)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(spin("ie-progress", 16., tw("blue-500")))
                        .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child(progress.title.clone())),
                )
                .child(div().flex().flex_col().gap(px(6.)).children(progress.steps.iter().enumerate().map(|(index, step)| {
                    let done = index < progress.current_step;
                    let active = index == progress.current_step;
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .tw_text_xs()
                        .child(if done {
                            Icon::new(IconName::CircleCheck).size(px(14.)).text_color(rexa_ui::ink("emerald-500")).into_any_element()
                        } else if active {
                            spin("ie-step", 14., tw("blue-500")).into_any_element()
                        } else {
                            div().size(px(14.)).rounded(px(10.)).border_1().border_color(with_alpha(t.muted_foreground, 0.3)).into_any_element()
                        })
                        .child(div().text_color(if done || active { t.foreground } else { t.muted_foreground }).child(*step))
                })))
        });

        let table_export = self.table_export.clone();
        let export_section = if let Some((_, table, format)) = table_export.as_ref() {
            let format: &'static str = match format.as_str() {
                "sql" => "sql",
                "json" => "json",
                _ => "csv",
            };
            section(16.)
                .child(heading(IconName::Download, "blue-500", format!("Export {table}")))
                .child(div().tw_text_xs().text_color(t.muted_foreground).child("Export this table's current rows as JSON, CSV, or SQL insert statements."))
                .child(
                    div().flex().child(
                        Button::new("export-table")
                            .size(ButtonSize::Sm)
                            .icon(IconName::Download)
                            .label(format!("Export {}", format.to_uppercase()))
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| this.export(format, cx))),
                    ),
                )
        } else {
            section(16.)
                .child(heading(IconName::Download, "blue-500", "Export Schema / Data".into()))
                .child(div().tw_text_xs().text_color(t.muted_foreground).child("SQL exports schema definitions. JSON and CSV export database data."))
                .child(div().flex().flex_wrap().gap_2().children(["sql", "json", "csv"].into_iter().map(|format| {
                    let button = Button::new(format!("export-{format}"))
                        .size(ButtonSize::Sm)
                        .icon(IconName::Download)
                        .label(format!("Export {}", format.to_uppercase()))
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| this.export(format, cx)));
                    if format == "sql" { button } else { button.secondary() }
                })))
        };

        let file_label = self
            .file
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "no file selected".into());
        let import_format = self.import_format;
        let import_section = section(16.)
            .child(heading(IconName::Upload, "amber-500", "Import Full Database".into()))
            .child(div().tw_text_xs().text_color(t.muted_foreground).child("Import will replace current schemas/data with the uploaded backup."))
            .child(
                div().flex().flex_col().gap_2().child(small_label("Import Format")).child(div().flex().items_center().gap_2().children(
                    ["sql", "json", "csv"].into_iter().map(|format| {
                        let button = Button::new(format!("import-format-{format}"))
                            .size(ButtonSize::Sm)
                            .child(div().tw_text_xs().child(format.to_uppercase()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.import_format = format;
                                cx.notify();
                            }));
                        if import_format == format { button } else { button.secondary() }
                    }),
                )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(small_label("Backup File"))
                    // `<Input type="file">`: the shadcn input chrome with WebKit's
                    // "Choose File" control (file:bg-transparent file:font-medium).
                    .child(
                        div()
                            .id("import-file")
                            .h_9()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(t.input)
                            .when(t.dark, |d| d.bg(with_alpha(t.input, 0.3)))
                            .tw_text_sm()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.choose_file(cx)))
                            .child(div().flex_shrink_0().font_weight(FontWeight::MEDIUM).text_color(t.foreground).child("Choose File"))
                            .child(div().min_w_0().truncate().text_color(t.foreground).child(file_label)),
                    ),
            )
            .child(
                div().flex().child(
                    Button::new("import-recreate")
                        .destructive()
                        .size(ButtonSize::Sm)
                        .icon(IconName::FileUp)
                        .label("Import And Recreate")
                        .disabled(self.file.is_none() || busy)
                        .on_click(cx.listener(|this, _, _, cx| this.import(cx))),
                ),
            );

        div()
            .id("import-export")
            .size_full()
            .overflow_y_scrollbar()
            .bg(t.background)
            .text_color(t.foreground)
            .child(
                div()
                    .mx_auto()
                    .w_full()
                    .max_w(px(768.))
                    .flex()
                    .flex_col()
                    .gap(px(40.))
                    .py_12()
                    .px_6()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child("Export"))
                            .child(div().tw_text_xs().text_color(t.muted_foreground).child("Export schema as SQL or export data as JSON/CSV.")),
                    )
                    .children(progress)
                    .child(export_section)
                    .when(table_export.is_none(), |page| page.child(import_section)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use rexa_drivers::{Cell, Driver, SqliteDriver};

    #[tokio::test]
    async fn sql_table_export_restores_blobs_and_skips_generated_columns() {
        // Created through rusqlite: the driver's `execute` compiles Postgres syntax,
        // which has no VIRTUAL generated columns.
        let path = std::env::temp_dir().join(format!("rexa-export-test-{}-{}.db", std::process::id(), chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)));
        {
            let db = rusqlite::Connection::open(&path).unwrap();
            db.execute_batch(
                "CREATE TABLE t(id INTEGER PRIMARY KEY, b BLOB, n TEXT, g INTEGER GENERATED ALWAYS AS (id * 2) VIRTUAL, h INTEGER GENERATED ALWAYS AS (id * 3) STORED); \
                 INSERT INTO t(id, b, n) VALUES (1, X'00ff', 'a''b'), (2, NULL, '00ff');",
            )
            .unwrap();
        }
        let driver: Arc<dyn Driver> = Arc::new(SqliteDriver::open(path.to_str().unwrap()).unwrap());
        let sql = String::from_utf8(export_table(driver.clone(), "", "t", "sql", &Default::default()).await.unwrap()).unwrap();
        assert!(!sql.contains("\"g\"") && !sql.contains("\"h\""), "{sql}");
        assert!(sql.contains("X'00ff'"), "{sql}");
        driver.execute("DELETE FROM t", 1).await.unwrap();
        driver.execute(&sql, 10).await.unwrap();
        let r = driver.execute("SELECT typeof(b), hex(b), n, typeof(n), g FROM t ORDER BY id", 10).await.unwrap();
        drop(driver);
        let _ = std::fs::remove_file(&path);
        let text = |s: &str| Cell::Text(s.into());
        assert_eq!(r.rows[0], vec![text("blob"), text("00FF"), text("a'b"), text("text"), text("2")]);
        assert_eq!(r.rows[1], vec![text("null"), text(""), text("00ff"), text("text"), text("4")]);
    }

    #[test]
    fn binary_literals_per_dialect() {
        assert_eq!(sql_literal(Dialect::Sqlite, true, "00ff"), "X'00ff'");
        assert_eq!(sql_literal(Dialect::MySql, true, ""), "X''");
        assert_eq!(sql_literal(Dialect::MsSql, true, "0a"), "0x0a");
        assert_eq!(sql_literal(Dialect::Postgres, true, "\\x00ff"), "'\\x00ff'");
        assert_eq!(sql_literal(Dialect::Sqlite, false, "00ff"), "'00ff'");
        // Not hex (text that landed in a blob-typed column): stays a string.
        assert_eq!(sql_literal(Dialect::Sqlite, true, "abc"), "'abc'");
    }

    #[test]
    fn bundle_round_trips_through_each_format() {
        for format in ["sql", "json", "csv"] {
            let bundle = build_bundle("CREATE TABLE a (id int);", "INSERT INTO a VALUES (1);", format).unwrap();
            let (schema, data) = parse_bundle(&bundle, format).unwrap();
            assert_eq!(schema, "CREATE TABLE a (id int);", "{format}");
            assert_eq!(data.as_deref(), Some("INSERT INTO a VALUES (1);"), "{format}");
        }
    }

    #[test]
    fn bundle_splits_schema_from_marked_data() {
        let payload = "CREATE TABLE public.users (id int);\n\n-- Data for public.users (1 rows)\nINSERT INTO \"public\".\"users\" (\"id\") VALUES (1);\n";
        let (schema, data) = split_bundle_payload(payload);
        assert_eq!(schema, "CREATE TABLE public.users (id int);");
        let data = data.unwrap();
        assert!(data.starts_with("-- Data for public.users"));
        assert!(data.contains("INSERT INTO"));
    }

    #[test]
    fn bundle_classifies_legacy_inserts_as_data() {
        let payload = "CREATE TABLE child (id int);\nCREATE TABLE parent (id int);\nINSERT INTO child (id) VALUES (1);\nINSERT INTO parent (id) VALUES (1);";
        let (schema, data) = split_bundle_payload(payload);
        assert_eq!(schema, "CREATE TABLE child (id int);\nCREATE TABLE parent (id int);");
        assert_eq!(data.as_deref(), Some("INSERT INTO child (id) VALUES (1);\nINSERT INTO parent (id) VALUES (1);"));
    }
}

pub fn init(cx: &mut App) {
    Registry::tab(
        cx,
        "rexa-features-import-export",
        |spec, session, _window, cx| {
            let TabSpec::View { view, params } = spec else {
                return None;
            };
            if view != "import-export" {
                return None;
            }
            if session.driver.kind() == Kind::MongoDb {
                return Some(cx.new(|cx| mongo::Export::new(session, &params, cx)).into());
            }
            let params = params.clone();
            Some(cx.new(|_| ImportExport::new(session, &params)).into())
        },
    );
}

async fn export_table(
    driver: Arc<dyn rexa_drivers::Driver>,
    schema: &str,
    table: &str,
    format: &str,
    mask: &rexa_store::masking::MaskConfig,
) -> anyhow::Result<Vec<u8>> {
    if matches!(
        driver.kind(),
        Kind::MongoDb | Kind::Redis | Kind::SpacetimeDb
    ) {
        anyhow::bail!(
            "Table export is not supported for {} connections.",
            driver.kind().as_str()
        );
    }
    let dialect = driver.dialect();
    let table_ref = dialect.table_ref(schema, table);
    let mut result = driver
        .execute_readonly(&format!("SELECT * FROM {table_ref}"), 10_000)
        .await?;
    result.apply_mask(mask, Some(&format!("{schema}.{table}")));
    if result.truncated {
        anyhow::bail!("Table export is limited to 10,000 rows and this table exceeds that limit.");
    }
    let mut records = Vec::with_capacity(result.rows.len());
    for row in &result.rows {
        let mut record = serde_json::Map::new();
        for (index, column) in result.columns.iter().enumerate() {
            let cell = row
                .get(index)
                .ok_or_else(|| anyhow::anyhow!("A row did not match the result columns."))?;
            record.insert(
                column.clone(),
                cell.as_str()
                    .map(|s| Value::String(s.to_string()))
                    .unwrap_or(Value::Null),
            );
        }
        records.push(Value::Object(record));
    }
    match format {
        "json" => Ok(serde_json::to_string_pretty(&records)?.into_bytes()),
        "xlsx" => rexa_sql::export::export_bytes(rexa_sql::export::ExportFormat::Xlsx, &result),
        "parquet" => rexa_sql::export::export_bytes(rexa_sql::export::ExportFormat::Parquet, &result),
        "csv" => {
            let mut lines = vec![result
                .columns
                .iter()
                .map(|v| csv_cell(v))
                .collect::<Vec<_>>()
                .join(",")];
            lines.extend(result.rows.iter().map(|row| {
                row.iter()
                    .map(|cell| csv_cell(cell.as_str().unwrap_or_default()))
                    .collect::<Vec<_>>()
                    .join(",")
            }));
            Ok(lines.join("\n").into_bytes())
        }
        "sql" => {
            let info = insert_column_info(&driver, schema, table).await?;
            Ok(sql_inserts(&result, dialect, &table_ref, &info)?.join("\n").into_bytes())
        }
        _ => anyhow::bail!("Unsupported export format."),
    }
}

/// Column facts the INSERT export needs beyond `SELECT *`'s result.
#[derive(Default)]
struct InsertColumnInfo {
    /// Generated (computed) columns: callers cannot write them, so they are left out.
    generated: HashSet<String>,
    /// Postgres `GENERATED ALWAYS AS IDENTITY` columns: keeping their values needs
    /// `OVERRIDING SYSTEM VALUE`.
    identity_always: HashSet<String>,
}

async fn insert_column_info(driver: &Arc<dyn rexa_drivers::Driver>, schema: &str, table: &str) -> anyhow::Result<InsertColumnInfo> {
    let dialect = driver.dialect();
    let mut info = InsertColumnInfo::default();
    match dialect {
        // `pragma_table_info` hides generated columns; `table_xinfo` marks them
        // hidden = 2 (VIRTUAL) or 3 (STORED).
        Dialect::Sqlite => {
            let schema = if schema.is_empty() { "main" } else { schema };
            let sql = format!(
                "SELECT name FROM pragma_table_xinfo({}, {}) WHERE hidden IN (2, 3)",
                dialect.quote_str(table),
                dialect.quote_str(schema)
            );
            info.generated = driver.execute_readonly(&sql, usize::MAX).await?.first_column().into_iter().collect();
        }
        Dialect::Postgres | Dialect::MySql => {
            for column in driver.table_structure(&TableRef::new(schema, table)).await? {
                if column.generation_expression.as_deref().is_some_and(|e| !e.trim().is_empty()) {
                    info.generated.insert(column.column_name.clone());
                }
                if dialect == Dialect::Postgres && column.identity_generation.as_deref().is_some_and(|g| g.eq_ignore_ascii_case("ALWAYS")) {
                    info.identity_always.insert(column.column_name);
                }
            }
        }
        _ => {}
    }
    Ok(info)
}

/// One `INSERT` per row, writable columns only, binary cells as binary literals.
fn sql_inserts(result: &QueryResult, dialect: Dialect, table_ref: &str, info: &InsertColumnInfo) -> anyhow::Result<Vec<String>> {
    let keep: Vec<usize> = (0..result.columns.len()).filter(|&i| !info.generated.contains(&result.columns[i])).collect();
    if keep.is_empty() {
        anyhow::bail!("The selected table has no exportable columns.");
    }
    let columns = keep.iter().map(|&i| dialect.quote_ident(&result.columns[i])).collect::<Vec<_>>().join(", ");
    let overriding = if keep.iter().any(|&i| info.identity_always.contains(&result.columns[i])) { " OVERRIDING SYSTEM VALUE" } else { "" };
    let binary: Vec<bool> = keep.iter().map(|&i| result.column_type(i).category == TypeCategory::Binary).collect();
    result
        .rows
        .iter()
        .map(|row| {
            let values = keep
                .iter()
                .zip(&binary)
                .map(|(&i, &binary)| {
                    let cell = row.get(i).ok_or_else(|| anyhow::anyhow!("A row did not match the result columns."))?;
                    Ok(cell.as_str().map_or_else(|| "NULL".to_string(), |value| sql_literal(dialect, binary, value)))
                })
                .collect::<anyhow::Result<Vec<_>>>()?
                .join(", ");
            Ok(format!("INSERT INTO {table_ref} ({columns}){overriding} VALUES ({values});"))
        })
        .collect()
}

/// A cell as an SQL literal. Drivers hand binary cells over as hex text (SQLite,
/// MySQL, SQL Server: bare hex; Postgres: `\x…`, which `bytea` input accepts as a
/// plain string), so bare hex is written back as a binary literal, not text.
fn sql_literal(dialect: Dialect, binary: bool, value: &str) -> String {
    let bare_hex = value.len() % 2 == 0 && value.bytes().all(|b| b.is_ascii_hexdigit());
    match dialect {
        Dialect::Sqlite | Dialect::MySql if binary && bare_hex => format!("X'{value}'"),
        Dialect::MsSql if binary && bare_hex => format!("0x{value}"),
        _ => dialect.quote_str(value),
    }
}

fn csv_cell(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}
