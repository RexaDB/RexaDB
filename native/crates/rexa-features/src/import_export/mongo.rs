use super::*;
use rexa_drivers::{MongoExport, MongoFormat};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub(super) struct Export {
    session: Arc<Session>,
    databases: Vec<String>,
    database: String,
    names: Vec<String>,
    selected: HashSet<String>,
    format: MongoFormat,
    busy: bool,
    status: String,
    cancel: Option<Arc<AtomicBool>>,
}

impl Drop for Export {
    fn drop(&mut self) {
        if let Some(flag) = &self.cancel {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

impl Export {
    pub(super) fn new(session: Arc<Session>, params: &Value, cx: &mut Context<Self>) -> Self {
        let database = params["schema"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| rexa_drivers::mongo_database(&session.connection.connection_string));
        let mut view = Self {
            session,
            databases: vec![database.clone()],
            database,
            names: vec![],
            selected: HashSet::new(),
            format: MongoFormat::ExtendedJson,
            busy: false,
            status: String::new(),
            cancel: None,
        };
        view.load(params["table"].as_str().map(str::to_owned), cx);
        view
    }

    fn load(&mut self, only: Option<String>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = "Loading collections…".into();
        self.names.clear();
        self.selected.clear();
        let driver = self.session.driver.clone();
        let db = self.database.clone();
        cx.spawn(async move |this, cx| {
            let result = runtime::spawn(async move {
                let mut databases = driver.databases().await.unwrap_or_default();
                if !databases.contains(&db) {
                    databases.push(db.clone());
                }
                databases.sort();
                Ok((databases, driver.mongo_collections(&db).await))
            })
            .await;
            this.update(cx, |view, cx| {
                view.busy = false;
                match result.and_then(|(databases, names)| {
                    view.databases = databases;
                    names
                }) {
                    Ok(names) => {
                        view.selected = names
                            .iter()
                            .filter(|n| only.as_ref().is_none_or(|one| one == *n))
                            .cloned()
                            .collect();
                        view.status = if names.is_empty() {
                            "No user collections in this database.".into()
                        } else {
                            String::new()
                        };
                        view.names = names;
                    }
                    Err(e) => view.status = format!("Could not list collections. {e}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.selected.is_empty() {
            return;
        }
        let driver = self.session.driver.clone();
        let database = self.database.clone();
        let collections: Vec<_> = self
            .names
            .iter()
            .filter(|n| self.selected.contains(*n))
            .cloned()
            .collect();
        let format = self.format;
        let mask = export_mask(&self.session);
        let prompt = cx.prompt_for_new_path(
            &std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default(),
            Some("collections.zip"),
        );
        self.busy = true;
        self.status = "Choose a destination…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = match prompt.await {
                Ok(Ok(Some(destination))) => {
                    let cancel = Arc::new(AtomicBool::new(false));
                    let current = Arc::new(AtomicUsize::new(0));
                    let index = current.clone();
                    let count = collections.len();
                    if this
                        .update(cx, |view, cx| {
                            view.cancel = Some(cancel.clone());
                            view.status = "Preparing ZIP…".into();
                            cx.notify()
                        })
                        .is_err()
                    {
                        return;
                    }
                    let tracker = cancel.clone();
                    let labels = collections.clone();
                    let weak = this.clone();
                    cx.spawn(async move |cx| loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(150))
                            .await;
                        let i = current.load(Ordering::Relaxed);
                        if !weak
                            .update(cx, |view, cx| {
                                if !view
                                    .cancel
                                    .as_ref()
                                    .is_some_and(|f| Arc::ptr_eq(f, &tracker))
                                    || tracker.load(Ordering::Relaxed)
                                {
                                    return false;
                                }
                                view.status =
                                    format!("Exporting {} of {count} · {}", i + 1, labels[i]);
                                cx.notify();
                                true
                            })
                            .unwrap_or(false)
                        {
                            break;
                        }
                    })
                    .detach();
                    runtime::spawn(async move {
                        let n = driver
                            .export_mongo(MongoExport {
                                database,
                                collections,
                                format,
                                destination,
                                mask,
                                cancel,
                                progress: Box::new(move |i, _| index.store(i, Ordering::Relaxed)),
                            })
                            .await?;
                        Ok(format!("Saved {count} collections · {n} documents"))
                    })
                    .await
                }
                Ok(Err(e)) => Err(e.into()),
                _ => Ok("Export cancelled".to_string()),
            };
            this.update(cx, |view, cx| {
                view.status = result.unwrap_or_else(|e| {
                    if view
                        .cancel
                        .as_ref()
                        .is_some_and(|v| v.load(Ordering::Relaxed))
                    {
                        "Export cancelled".into()
                    } else {
                        format!("Export failed. {e}")
                    }
                });
                view.busy = false;
                view.cancel = None;
                cx.notify()
            })
            .ok();
        })
        .detach();
    }
}

impl Render for Export {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let all = self.selected.len() == self.names.len();
        let busy = self.busy;
        let databases = self.databases.iter().enumerate().map(|(i, name)| {
            let db = name.clone();
            let button = Button::new(format!("mongo-db-{i}"))
                .label(name.clone())
                .size(ButtonSize::Sm)
                .disabled(busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.busy && this.database != db {
                        this.database = db.clone();
                        this.load(None, cx);
                    }
                }));
            if name == &self.database {
                button
            } else {
                button.secondary()
            }
        });
        let formats = [
            ("JSON", MongoFormat::Json),
            ("Extended JSON", MongoFormat::ExtendedJson),
            ("BSON", MongoFormat::Bson),
        ];
        let buttons = formats.into_iter().map(|(label, format)| {
            let button = Button::new(label)
                .label(label)
                .size(ButtonSize::Sm)
                .disabled(busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.format = format;
                    cx.notify()
                }));
            if format == self.format {
                button
            } else {
                button.secondary()
            }
        });
        let description = match self.format {
            MongoFormat::Json => "Relaxed Extended JSON arrays for easier reading.",
            MongoFormat::ExtendedJson => "Canonical Extended JSON arrays preserve MongoDB types.",
            MongoFormat::Bson => "Raw BSON documents for each collection.",
        };
        let mut body = div().mx_auto().w_full().max_w(px(760.)).py_10().px_6().flex().flex_col().gap_4()
            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Export collections"))
            .child(div().tw_text_sm().text_color(t.muted_foreground)
                .child("Save one file per collection in a ZIP. Views, system collections and indexes are excluded."))
            .child(div().tw_text_sm().child("Database"))
            .child(div().flex().flex_wrap().gap_2().children(databases))
            .child(div().tw_text_sm().child("File format"))
            .child(div().flex().flex_wrap().gap_2().children(buttons))
            .child(div().tw_text_xs().text_color(t.muted_foreground).child(description));
        let mut bar = div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().tw_text_sm().child(format!(
                "{} of {} selected",
                self.selected.len(),
                self.names.len()
            )))
            .child(
                Button::new("select-all")
                    .ghost()
                    .label(if all { "Clear selection" } else { "Select all" })
                    .disabled(busy || self.names.is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if all {
                            this.selected.clear()
                        } else {
                            this.selected = this.names.iter().cloned().collect()
                        }
                        cx.notify()
                    })),
            )
            .child(div().flex_1())
            .child(
                Button::new("refresh")
                    .ghost()
                    .label("Refresh")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.load(None, cx))),
            );
        if let Some(flag) = self.cancel.clone() {
            bar = bar.child(
                Button::new("cancel")
                    .secondary()
                    .label("Cancel")
                    .disabled(flag.load(Ordering::Relaxed))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        flag.store(true, Ordering::Relaxed);
                        this.status = "Cancelling…".into();
                        cx.notify()
                    })),
            );
        } else {
            bar = bar.child(
                Button::new("save-zip")
                    .icon(IconName::Download)
                    .label("Export ZIP")
                    .disabled(busy || self.selected.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            );
        }
        body = body.child(bar);
        if !self.status.is_empty() {
            body = body.child(div().tw_text_sm().child(self.status.clone()))
        }
        if !self.names.is_empty() {
            body = body.child(
                div()
                    .rounded(px(10.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(t.border)
                    .children(self.names.iter().enumerate().map(|(i, name)| {
                        let key = name.clone();
                        let selected = self.selected.contains(name);
                        div()
                            .id(("mongo-collection", i))
                            .flex()
                            .items_center()
                            .gap_3()
                            .px_4()
                            .py_2()
                            .tw_text_sm()
                            .when(!busy, |row| {
                                row.cursor_pointer()
                                    .hover(|s| s.bg(t.muted))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.selected.remove(&key) {
                                            this.selected.insert(key.clone());
                                        }
                                        cx.notify()
                                    }))
                            })
                            .child(
                                div()
                                    .size_4()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(t.muted_foreground)
                                    .when(selected, |el| {
                                        el.bg(t.foreground).child(
                                            Icon::new(IconName::Check)
                                                .size(px(13.))
                                                .text_color(t.background),
                                        )
                                    }),
                            )
                            .child(name.clone())
                    })),
            );
        }
        div()
            .id("mongo-export-page")
            .size_full()
            .overflow_y_scrollbar()
            .bg(t.background)
            .text_color(t.foreground)
            .child(body)
    }
}
