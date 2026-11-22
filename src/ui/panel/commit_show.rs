/*! What 'jj show' says about a change, as a details panel shows it.
 */

use super::output_cache::OutputKey;
use super::output_cache::OutputOptions;
use super::output_cache::OutputRequest;
use super::output_panel::OutputPanel;
use crate::app::TabId;
use crate::background_tasks::TaskOutput;
use crate::background_tasks::TaskSlot;
use crate::commander::cancel::CancelToken;
use crate::commander::ids::ChangeId;
use crate::commander::log::Head;
use crate::commander::new_commander;
use crate::env::DiffFormat;

/// A details panel showing what 'jj show' says about a change.
pub type CommitShowPanel = OutputPanel<CommitShowKey>;

/// Which panel requested a commit's details.
#[derive(PartialEq, Eq, Hash, Clone, Debug)]
pub enum CommitShowSubject {
    Log(Head),
    Bookmark(Head),
}

impl CommitShowSubject {
    fn head(&self) -> &Head {
        match self {
            Self::Log(head) | Self::Bookmark(head) => head,
        }
    }
}

/// The change and formatting a 'jj show' output belongs to
#[derive(PartialEq, Eq, Hash, Clone, Debug)]
pub struct CommitShowKey {
    subject: CommitShowSubject,
    format: DiffFormat,
}

impl CommitShowKey {
    fn shows_inline_stat(&self) -> bool {
        matches!(self.subject, CommitShowSubject::Log(_)) && self.format.supports_inline_stat()
    }
}

impl OutputKey for CommitShowKey {
    type Subject = CommitShowSubject;
    type Identity = ChangeId;

    const COMMAND: &'static str = "jj show";

    fn new(subject: CommitShowSubject, format: DiffFormat) -> Self {
        Self { subject, format }
    }

    fn format(&self) -> &DiffFormat {
        &self.format
    }

    fn identity(&self) -> Option<ChangeId> {
        let head = self.subject.head();
        (!head.divergent).then(|| head.change_id.clone())
    }

    fn render_width(&self, panel_width: usize) -> usize {
        if self.shows_inline_stat() {
            DiffFormat::Stat.render_width(panel_width)
        } else {
            self.format.render_width(panel_width)
        }
    }

    fn run(&self, options: OutputOptions, cancel: &CancelToken) -> TaskOutput {
        let mut commander = new_commander();
        commander.limit_width(options.width);
        let commit_id = &self.subject.head().commit_id;
        if self.shows_inline_stat() {
            return Ok(commander.run_jj_commit_show_with_stat(
                commit_id,
                &self.format,
                options.context_lines,
                cancel,
            )?);
        }
        Ok(commander
            .build_jj_commit_show(commit_id, &self.format, true)
            .diff_context(options.context_lines)
            .color()
            .run_cancellable(cancel)?)
    }

    fn slot(owner: TabId, request: OutputRequest<Self>) -> TaskSlot {
        TaskSlot::CommitShow(owner, request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commander::MIN_SETTABLE_WIDTH;
    use crate::commander::ids::CommitId;

    fn head() -> Head {
        Head {
            change_id: ChangeId("change".to_owned()),
            commit_id: CommitId("commit".to_owned()),
            divergent: false,
            immutable: false,
            local_bookmarks: Vec::new(),
        }
    }

    #[test]
    fn inline_stats_make_log_patches_sensitive_to_panel_width() {
        for format in [DiffFormat::ColorWords, DiffFormat::Git] {
            let log = CommitShowKey::new(CommitShowSubject::Log(head()), format.clone());
            let bookmark = CommitShowKey::new(CommitShowSubject::Bookmark(head()), format);
            assert!(log.shows_inline_stat());
            assert!(!bookmark.shows_inline_stat());
            assert_eq!(log.render_width(MIN_SETTABLE_WIDTH - 1), 0);
            assert!(
                OutputRequest::new(log.clone(), 48).conflicts_with(&OutputRequest::new(log, 96))
            );
            assert_eq!(
                OutputRequest::new(bookmark.clone(), 48),
                OutputRequest::new(bookmark, 96)
            );
        }
    }

    #[test]
    fn explicitly_short_formats_keep_their_original_width() {
        for format in [DiffFormat::Summary, DiffFormat::Stat] {
            let log = CommitShowKey::new(CommitShowSubject::Log(head()), format.clone());
            assert!(!log.shows_inline_stat());
            assert_eq!(log.render_width(48), format.render_width(48));
        }
    }
}
