use gpui::{Context, Div, PathPromptOptions, div, prelude::*};

use super::metadata::{self, ConflictPolicy, Preview};
use super::{Desktop, Screen, action, heading, note};

#[derive(Default)]
pub(super) struct State {
    pub(super) review: Option<Preview>,
    status: Option<String>,
}

enum Outcome {
    Cancelled,
    Review(Preview),
    Exported(usize),
}

impl Screen {
    fn choose_metadata(&mut self, import: bool, cx: &mut Context<Desktop>) {
        if self.inventory_busy() || self.editor.is_some() || self.deleting.is_some() {
            return;
        }
        let directory = dirs::document_dir().or_else(dirs::home_dir);
        if !import && directory.is_none() {
            self.error = Some("Couldn’t find a starting location for the save dialog.");
            return;
        }
        self.saving = true;
        self.error = None;
        self.metadata.status = Some(if import {
            "Reading host metadata…".into()
        } else {
            "Exporting host metadata…".into()
        });
        let executor = cx.background_executor().clone();
        let task = if import {
            let selected = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Choose a host metadata JSON file".into()),
            });
            cx.spawn(async move |_, _| match selected.await {
                Ok(Ok(Some(paths))) if paths.len() == 1 => {
                    executor
                        .spawn(async move { metadata::preview(&paths[0]).map(Outcome::Review) })
                        .await
                }
                Ok(Ok(None)) => Ok(Outcome::Cancelled),
                _ => Err("Couldn’t open the host metadata file picker."),
            })
        } else {
            let directory = directory.expect("a save directory was checked above");
            let selected = cx.prompt_for_new_path(&directory, Some("remote-workspace-hosts.json"));
            cx.spawn(async move |_, _| match selected.await {
                Ok(Ok(Some(path))) => {
                    executor
                        .spawn(async move { metadata::export(&path).map(Outcome::Exported) })
                        .await
                }
                Ok(Ok(None)) => Ok(Outcome::Cancelled),
                _ => Err("Couldn’t open the host metadata save dialog."),
            })
        };
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let home = &mut desktop.home;
                home.saving = false;
                home.metadata.status = None;
                match result {
                    Ok(Outcome::Cancelled) => {}
                    Ok(Outcome::Review(review)) => home.metadata.review = Some(review),
                    Ok(Outcome::Exported(count)) => {
                        home.metadata.status = Some(format!("Exported {count} host profiles."));
                    }
                    Err(error) => home.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_metadata(&mut self, policy: ConflictPolicy, cx: &mut Context<Desktop>) {
        let Some(review) = self.metadata.review.take() else {
            return;
        };
        self.saving = true;
        self.error = None;
        self.metadata.status = Some("Importing host metadata…".into());
        let task = cx
            .background_executor()
            .spawn(async move { metadata::apply(review, policy) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |desktop, cx| {
                let home = &mut desktop.home;
                home.saving = false;
                home.metadata.status = None;
                match result {
                    Ok((hosts, result)) => {
                        home.hosts = hosts;
                        home.keep_visible_selection();
                        home.metadata.status = Some(format!(
                            "Added {}, updated {}, skipped {}.",
                            result.added, result.updated, result.skipped
                        ));
                    }
                    Err(error) => home.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn metadata_controls(&self, cx: &mut Context<Desktop>) -> Div {
        let panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .children(self.metadata.status.clone().map(note));
        if let Some(review) = &self.metadata.review {
            let summary = review.summary();
            let mut controls = div().flex().flex_wrap().gap_2().child(action(
                "cancel-import",
                "Cancel",
                false,
                cx,
                |home, _, _| home.metadata.review = None,
            ));
            if summary.duplicates == 0 {
                controls = controls.child(action(
                    "confirm-import",
                    "Import hosts",
                    true,
                    cx,
                    |home, _, cx| {
                        home.apply_metadata(ConflictPolicy::Skip, cx);
                    },
                ));
            } else {
                for (id, label, policy) in [
                    ("import-skip", "Skip existing", ConflictPolicy::Skip),
                    ("import-keep", "Keep both", ConflictPolicy::KeepBoth),
                    (
                        "import-overwrite",
                        "Overwrite existing",
                        ConflictPolicy::Overwrite,
                    ),
                ] {
                    controls = controls.child(action(id, label, false, cx, move |home, _, cx| {
                        home.apply_metadata(policy, cx);
                    }));
                }
            }
            return panel
                .child(heading("Review import"))
                .child(note(format!(
                    "{} profiles · {} new · {} existing",
                    summary.total, summary.new, summary.duplicates
                )))
                .child(controls);
        }
        panel.when(!self.inventory_busy(), |panel| {
            panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(action(
                        "import-hosts",
                        "Import…",
                        false,
                        cx,
                        |home, _, cx| {
                            home.choose_metadata(true, cx);
                        },
                    ))
                    .child(action(
                        "export-hosts",
                        "Export…",
                        false,
                        cx,
                        |home, _, cx| {
                            home.choose_metadata(false, cx);
                        },
                    )),
            )
        })
    }
}
