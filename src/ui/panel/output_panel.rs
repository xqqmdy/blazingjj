/*! A details panel showing the output of a jj command.

The panel keeps what it is to show, and has the output for it produced by
a background task, so that a command jj takes a while to answer leaves the
UI responsive. What it has rendered goes into a
[cache](super::output_cache), so that coming back to it is instant.
*/

use ratatui::layout::Rect;
use ratatui::prelude::Frame;
use ratatui::text::Line;
use ratatui::text::Text;
use tracing::error;

use super::DetailsPanel;
use super::LargeStringContent;
use super::MouseInput;
use super::PanelMouseInput;
use super::TextContent;
use super::output_cache::OutputCache;
use super::output_cache::OutputKey;
use super::output_cache::OutputRequest;
use crate::app::TabId;
use crate::background_tasks::BackgroundTasks;
use crate::background_tasks::TaskOutput;
use crate::env::DiffFormat;
use crate::env::get_env;
use crate::event::Mouse;
use crate::keybinds::DetailsPanelEvent;
use crate::theme::Role;
use crate::ui::styles::panel_title;
use crate::ui::utils::PanelWait;
use crate::ui::utils::error_text;

/// How many of the documents just after the one on screen are produced
/// before the user asks for them.
const PREFETCH_AHEAD: usize = 5;

/// What the panel renders, and the title it renders it under. The title
/// travels with the content, so that what is left on screen while the
/// next thing is produced keeps the title it went up with.
#[derive(Clone)]
struct Shown<K> {
    key: K,
    title: String,
}

/// A details panel showing jj output, as described in the [module
/// documentation](self).
pub struct OutputPanel<K: OutputKey> {
    /// The tab this panel belongs to, so that the results of the tasks it
    /// submits find their way back to it
    owner: TabId,

    /// The panel the output is rendered into
    panel: DetailsPanel,

    /// What to show, if there is anything
    subject: Option<K::Subject>,

    /// What the panel may come to show, in the order the tab lists it in.
    /// The ones just after `subject` are produced ahead of being asked for.
    active: Vec<K::Subject>,

    /// The title to show `subject` under
    title: String,

    /// What the panel renders. This lags behind `subject` while we wait
    /// for the command
    shown: Option<Shown<K>>,

    /// Cached output
    cache: OutputCache<K>,

    /// The output the panel wants, as it wants it rendered
    request: Option<OutputRequest<K>>,

    /// The wait for the output of `request`
    wait: PanelWait,

    /// The format changes are rendered in
    diff_format: DiffFormat,

    /// The format the configuration asks for, which the panel goes back
    /// to when it changes rather than whenever anything else does.
    configured_format: DiffFormat,

    /// A session override after the user adjusts the context in this tab.
    diff_context_lines: Option<usize>,

    /// Where the command is run, so it does not block the UI thread
    background_tasks: BackgroundTasks,
}

impl<K: OutputKey> OutputPanel<K> {
    /// An empty panel, showing nothing yet.
    pub fn new(owner: TabId, background_tasks: BackgroundTasks) -> Self {
        Self {
            owner,
            panel: DetailsPanel::new(),
            subject: None,
            active: Vec::new(),
            title: String::new(),
            shown: None,
            cache: OutputCache::new(),
            request: None,
            wait: PanelWait::default(),
            diff_format: get_env().jj_config.diff_format(),
            configured_format: get_env().jj_config.diff_format(),
            diff_context_lines: None,
            background_tasks,
        }
    }

    /// Show `subject` under `title`. Without a subject the panel stays
    /// empty under the title.
    pub fn show(&mut self, subject: Option<K::Subject>, title: String) {
        self.subject = subject;
        self.title = title;
        // A tab syncs its panels after the main loop has called
        // [Self::update], so waiting for the next one would leave the
        // panel a frame behind.
        self.update();
    }

    /// Make sure the panel has asked for what it is to show at the
    /// width it was last drawn at.
    pub fn update(&mut self) {
        self.update_for_width(self.panel.columns() as usize);
    }

    /// Change the context from its current value, or from the jj default
    /// before the first adjustment. Tools that control their own context
    /// and short formats have no context to adjust here.
    pub fn adjust_context_lines(&mut self, step: isize) {
        let Some(default) = get_env().jj_config.diff_context_lines(&self.diff_format) else {
            return;
        };
        let current = self.diff_context_lines.unwrap_or(default);
        let next = current.saturating_add_signed(step);
        if next != current {
            self.diff_context_lines = Some(next);
            self.update();
        }
    }

    fn context_override(&self, format: &DiffFormat) -> Option<usize> {
        self.diff_context_lines
            .filter(|_| get_env().jj_config.diff_context_lines(format).is_some())
    }

    fn render_request(&self, subject: K::Subject, panel_width: usize) -> OutputRequest<K> {
        OutputRequest::new(K::new(subject, self.diff_format.clone()), panel_width)
            .with_context_lines(self.context_override(&self.diff_format))
    }

    fn update_for_width(&mut self, panel_width: usize) {
        let request = self
            .subject
            .clone()
            .map(|subject| self.render_request(subject, panel_width));

        if request != self.request {
            // A rendering at a different size or context is no longer wanted.
            if let Some(stale) = &self.request
                && request
                    .as_ref()
                    .is_some_and(|request| request.conflicts_with(stale))
            {
                self.background_tasks
                    .cancel(&K::slot(self.owner, stale.clone()));
            }
            self.request = request;
            self.wait.end();
        }

        self.submit_shown(panel_width);
        self.prefetch_ahead(panel_width);
    }

    /// Have the output the panel is to show produced, unless the cache can
    /// already serve it.
    fn submit_shown(&mut self, panel_width: usize) {
        let Some(request) = self.request.clone() else {
            return;
        };
        // There is nothing to fill before the first frame or when the
        // panel does not have room for content.
        if panel_width == 0 || self.cache.is_fresh(&request) {
            self.wait.end();
            return;
        }

        self.wait.begin();
        self.submit(request);
    }

    /// Have the document after the one on screen produced, so that moving
    /// the selection onto it finds it already there. Only one runs at a
    /// time, and only once the panel has what it shows, so what the user
    /// is waiting for never queues behind a document nobody asked for.
    fn prefetch_ahead(&mut self, panel_width: usize) {
        if panel_width == 0 || self.wait.is_waiting() {
            return;
        }

        let Some(shown) = &self.subject else {
            return;
        };
        let Some(request) = ahead_of(&self.active, shown, PREFETCH_AHEAD)
            .iter()
            .map(|subject| self.render_request(subject.clone(), panel_width))
            .find(|request| !self.cache.is_fresh(request))
        else {
            return;
        };

        self.submit(request);
    }

    /// Run `request` in the background. A request already in flight is
    /// left to finish, so re-submitting the one we are still waiting for
    /// costs nothing.
    fn submit(&self, request: OutputRequest<K>) {
        self.background_tasks
            .submit(K::slot(self.owner, request.clone()), move |cancel| {
                request.run(cancel)
            });
    }

    /// Take the output of a finished command into the cache.
    ///
    /// A result for something the user has already moved on from is cached
    /// too: it is what makes coming back to it instant.
    pub fn task_done(&mut self, request: OutputRequest<K>, output: TaskOutput) {
        // Discard obsolete renderings rather than letting one replace the
        // current output, even if it was prefetched for a different item.
        if request.context_lines() != self.context_override(request.key().format())
            || self
                .request
                .as_ref()
                .is_some_and(|wanted| wanted.conflicts_with(&request))
        {
            return;
        }

        // A failing command has nothing useful to display, so the error is
        // cached in place of the output and shown instead of it.
        if let Err(err) = &output {
            error!("'{}' failed: {err}", K::COMMAND);
        }

        if self.request.as_ref() == Some(&request) {
            self.wait.end();
        }
        self.cache.insert_document(request.into_value(output));
    }

    /// Whether what the panel shows changes without anything happening,
    /// because it is waiting for output it wants or is saying something
    /// that goes away on its own.
    pub fn needs_periodic_redraw(&self) -> bool {
        self.wait.is_waiting() || self.panel.is_flashing()
    }

    /// Declare what is worth keeping in the cache. Whatever the panel may
    /// come to show belongs here, so that the output for a change that has
    /// been rewritten stands in for it until the new one is ready.
    pub fn set_active(&mut self, subjects: Vec<K::Subject>) {
        self.active = subjects.clone();
        self.cache.set_active(subjects, &self.diff_format);
    }

    /// Produce everything the panel comes to show again, the repo having
    /// moved on since it was last rendered.
    pub fn mark_dirty(&mut self) {
        self.cache.mark_dirty();
    }

    /// Render in the format the configuration now asks for, whatever the
    /// panel was toggled to before it said so. A format it still asks
    /// for leaves the panel toggled where it is.
    pub fn config_changed(&mut self) {
        let configured = get_env().jj_config.diff_format();
        if configured != self.configured_format {
            self.configured_format = configured.clone();
            self.diff_format = configured;
        }
    }

    pub fn handle_event(&mut self, event: DetailsPanelEvent) {
        match event {
            // The next update asks for the output in the new format
            DetailsPanelEvent::ToggleDiffFormat => {
                self.diff_format = self.diff_format.get_next(&get_env().jj_config)
            }
            event => self.panel.handle_event(event),
        }
    }

    pub fn draw(&mut self, f: &mut Frame<'_>, area: Rect) {
        // Layout only knows the new width here. Ask for it now rather
        // than waiting for another input event or repo poll to wake us.
        let columns = DetailsPanel::columns_at(area);
        if columns != self.panel.columns() {
            self.update_for_width(columns as usize);
        }
        if let Some(shown) = self.to_render()
            && let Some(value) = self.cache.get(&shown.key)
        {
            let title = shown.title.clone();
            let format = format_hint(shown.key.format(), value.context_lines());
            // Read new content from its top, but stay put while what is
            // on screen is only being produced again
            let on_screen = self.shown.as_ref().map(|shown| &shown.key);
            if !same_document(on_screen, &shown.key) {
                self.panel.scroll_to(0);
            }

            match value.output() {
                Ok(document) => self
                    .panel
                    .render_context::<LargeStringContent>(document)
                    .title(panel_title(title))
                    .title_right(format)
                    .draw(f, area),
                Err(message) => {
                    let failed = format!("'{}' failed", K::COMMAND);
                    let text = error_text(&failed, &message)
                        .unwrap_or_else(|_| Text::raw(message.to_owned()));
                    self.panel
                        .render_context::<TextContent>(text)
                        .title(panel_title(title))
                        .title_right(format)
                        .draw(f, area);
                }
            }
            self.shown = Some(shown);
            return;
        }

        // Say that we are waiting, once the wait is worth saying
        let format = format_hint(&self.diff_format, self.context_override(&self.diff_format));
        self.panel
            .render_context::<TextContent>(self.wait.message(K::COMMAND))
            .title(panel_title(self.title.clone()))
            .title_right(format)
            .draw(f, area);
    }

    /// The content to render: what the panel is to show as soon as the
    /// cache can serve it, and what it already renders while we briefly
    /// wait for the command.
    fn to_render(&self) -> Option<Shown<K>> {
        let key = self.request.as_ref()?.key();
        if self.cache.get(key).is_some() {
            return Some(Shown {
                key: key.clone(),
                title: self.title.clone(),
            });
        }
        if self.wait.within_grace() {
            return self.shown.clone();
        }
        None
    }
}

fn format_hint(format: &DiffFormat, context_lines: Option<usize>) -> Line<'static> {
    let label = match context_lines {
        Some(lines) => format!(" {format} U{lines} "),
        None => format!(" {format} "),
    };
    Line::styled(label, Role::Hint.style())
}

/// The `count` subjects following `shown` in `active`. A subject the tab
/// no longer lists has nothing after it, so it yields none at all.
fn ahead_of<'a, S: PartialEq>(active: &'a [S], shown: &S, count: usize) -> &'a [S] {
    let Some(position) = active.iter().position(|subject| subject == shown) else {
        return &[];
    };
    let start = position + 1;
    &active[start..(start + count).min(active.len())]
}

/// Whether what is on screen is another rendering of `wanted` or can
/// stand in for it. A divergent change can only match its own key.
fn same_document<K: OutputKey>(on_screen: Option<&K>, wanted: &K) -> bool {
    on_screen.is_some_and(|on_screen| {
        on_screen == wanted
            || wanted
                .identity()
                .is_some_and(|identity| on_screen.identity() == Some(identity))
    })
}

impl<K: OutputKey> PanelMouseInput for OutputPanel<K> {
    fn input_mouse(&mut self, mouse: Mouse) -> MouseInput {
        self.panel.input_mouse(mouse)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::background_tasks::TaskSlot;
    use crate::commander::cancel::CancelToken;
    use crate::env::set_test_env;
    use crate::event::AppEvent;
    use crate::ui::panel::OutputOptions;

    #[derive(Clone, Debug, PartialEq, Eq, Hash)]
    struct WidthKey(DiffFormat);

    impl OutputKey for WidthKey {
        type Subject = ();
        type Identity = ();

        const COMMAND: &'static str = "render test output";

        fn new((): (), format: DiffFormat) -> Self {
            Self(format)
        }

        fn format(&self) -> &DiffFormat {
            &self.0
        }

        fn identity(&self) -> Option<()> {
            // A divergent change has no identity for a different key
            // to stand in for, but must keep its own scroll anchor.
            None
        }

        fn render_width(&self, panel_width: usize) -> usize {
            self.0.render_width(panel_width)
        }

        fn run(&self, options: OutputOptions, _cancel: &CancelToken) -> TaskOutput {
            let width = options.width;
            let lines = if width >= 100 || options.context_lines == Some(0) {
                5
            } else {
                80
            };
            let context = options
                .context_lines
                .map_or(String::new(), |lines| format!(", context {lines}"));
            Ok((1..=lines)
                .map(|row| format!("row {row:02}, width {width}{context}\n"))
                .collect())
        }

        fn slot(_owner: TabId, _request: OutputRequest<Self>) -> TaskSlot {
            // There is only one outstanding render in this fixture.
            TaskSlot::RepoOpId
        }
    }

    fn fixture(format: DiffFormat) -> (OutputPanel<WidthKey>, Receiver<AppEvent>) {
        set_test_env();
        let (sender, receiver) = mpsc::channel();
        let mut panel = OutputPanel::new(TabId::Files, BackgroundTasks::new(sender));
        panel.diff_format = format;
        panel.show(Some(()), " Test ".to_owned());
        (panel, receiver)
    }

    /// Draw just the details panel, inset from the left for a split, and
    /// return its first line of text from the test terminal.
    fn draw(
        panel: &mut OutputPanel<WidthKey>,
        terminal: &mut Terminal<TestBackend>,
        left: u16,
    ) -> String {
        terminal
            .draw(|f| {
                let area = f.area();
                panel.draw(f, Rect::new(left, area.y, area.width - left, area.height));
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        (left..buffer.area.width)
            .map(|x| buffer[(x, 1)].symbol())
            .collect()
    }

    fn finish_render(
        panel: &mut OutputPanel<WidthKey>,
        receiver: &Receiver<AppEvent>,
        width: usize,
    ) -> OutputRequest<WidthKey> {
        assert!(panel.needs_periodic_redraw());
        let AppEvent::TaskDone(result) = receiver.recv_timeout(Duration::from_secs(5)).unwrap()
        else {
            panic!("expected a render result");
        };
        let context = panel.context_override(&panel.diff_format);
        let request = OutputRequest::new(WidthKey(panel.diff_format.clone()), width)
            .with_context_lines(context);
        let first_line = match context {
            Some(lines) => format!("row 01, width {width}, context {lines}\n"),
            None => format!("row 01, width {width}\n"),
        };
        assert!(result.output.as_ref().unwrap().starts_with(&first_line));
        assert_eq!(panel.request.as_ref(), Some(&request));
        panel.background_tasks.finish(&result);
        panel.task_done(request.clone(), result.output);
        request
    }

    #[test]
    fn drawing_at_a_new_width_schedules_output_even_without_updates() {
        let (mut panel, receiver) = fixture(DiffFormat::DiffTool(None));
        let mut terminal = Terminal::new(TestBackend::new(120, 20)).unwrap();

        draw(&mut panel, &mut terminal, 60);
        let split_request = finish_render(&mut panel, &receiver, 56);
        assert!(draw(&mut panel, &mut terminal, 60).contains("row 01, width 56"));
        panel.handle_event(DetailsPanelEvent::ToggleWrap);
        panel.handle_event(DetailsPanelEvent::ScrollDownPage);
        assert!(draw(&mut panel, &mut terminal, 60).contains("row 19, width 56"));

        // A cached narrow document stays up until the full width render
        // arrives. The shorter wide render cannot show the old anchor.
        assert!(draw(&mut panel, &mut terminal, 0).contains("row 19, width 56"));
        finish_render(&mut panel, &receiver, 116);
        panel.task_done(split_request, Ok("late narrow output".to_owned()));
        assert!(draw(&mut panel, &mut terminal, 0).contains("row 01, width 116"));

        // The terminal itself gets narrower, without a tab toggle or any
        // periodic update to notice it. The longer output restores row 19.
        terminal.backend_mut().resize(100, 20);
        draw(&mut panel, &mut terminal, 0);
        finish_render(&mut panel, &receiver, 96);
        assert!(draw(&mut panel, &mut terminal, 0).contains("row 19, width 96"));

        terminal.backend_mut().resize(120, 20);
        draw(&mut panel, &mut terminal, 60);
        finish_render(&mut panel, &receiver, 56);
        assert!(draw(&mut panel, &mut terminal, 60).contains("row 19, width 56"));
    }

    #[test]
    fn a_cached_width_independent_document_does_not_run_again() {
        let (mut panel, receiver) = fixture(DiffFormat::Git);
        let mut terminal = Terminal::new(TestBackend::new(120, 20)).unwrap();

        draw(&mut panel, &mut terminal, 60);
        finish_render(&mut panel, &receiver, 0);
        assert!(draw(&mut panel, &mut terminal, 0).contains("row 01, width 0"));
        assert!(!panel.needs_periodic_redraw());
        assert!(!panel.background_tasks.is_running(&TaskSlot::RepoOpId));
    }

    #[test]
    fn context_changes_keep_the_anchor_and_ignore_late_old_output() {
        let (mut panel, receiver) = fixture(DiffFormat::Git);
        let mut terminal = Terminal::new(TestBackend::new(120, 20)).unwrap();

        draw(&mut panel, &mut terminal, 60);
        let default_request = finish_render(&mut panel, &receiver, 0);
        assert_eq!(default_request.context_lines(), None);
        draw(&mut panel, &mut terminal, 60);
        panel.handle_event(DetailsPanelEvent::ToggleWrap);
        panel.handle_event(DetailsPanelEvent::ScrollDownPage);
        assert!(draw(&mut panel, &mut terminal, 60).contains("row 19"));

        panel.adjust_context_lines(-3);
        let zero_request = finish_render(&mut panel, &receiver, 0);
        assert_eq!(zero_request.context_lines(), Some(0));
        panel.task_done(default_request, Ok("late default context".to_owned()));
        assert!(draw(&mut panel, &mut terminal, 60).contains("row 01, width 0, context 0"));
        assert!(
            terminal.backend().buffer().content()[60..120]
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
                .contains("git U0")
        );

        panel.adjust_context_lines(-1);
        assert_eq!(panel.request, Some(zero_request));
        assert!(!panel.needs_periodic_redraw());
        panel.adjust_context_lines(1);
        let one_request = finish_render(&mut panel, &receiver, 0);
        assert_eq!(one_request.context_lines(), Some(1));
        assert!(draw(&mut panel, &mut terminal, 60).contains("row 19, width 0, context 1"));
    }

    const ACTIVE: [u32; 5] = [1, 2, 3, 4, 5];

    #[test]
    fn the_documents_ahead_are_the_ones_the_selection_moves_onto() {
        assert_eq!(ahead_of(&ACTIVE, &1, 2), [2, 3]);
        assert_eq!(ahead_of(&ACTIVE, &3, 2), [4, 5]);
    }

    #[test]
    fn there_is_nothing_ahead_of_the_last_document() {
        assert!(ahead_of(&ACTIVE, &5, 2).is_empty());
    }

    #[test]
    fn asking_for_more_than_is_left_yields_what_is_left() {
        assert_eq!(ahead_of(&ACTIVE, &4, 3), [5]);
    }

    /// The panel may still show a change the log has since dropped, and
    /// its neighbours then say nothing about where the selection can go.
    #[test]
    fn a_document_that_is_no_longer_active_has_nothing_ahead_of_it() {
        assert!(ahead_of(&ACTIVE, &6, 2).is_empty());
    }
}
