use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use destination::{
    DestinationManager, PendingDestination, begin_destination_move, begin_destination_selection,
    cancel_destination_move, cancel_pending_destination, move_pdf_to_destination,
    remove_destination, save_pending_destination, update_pending_destination_name,
};
use pdf_proc::{RenderedPdfPage, get_pdf_pages, get_pdfs_in_folder};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect, Size},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
};
use ratatui_image::{Resize, StatefulImage, picker::Picker, protocol::StatefulProtocol};

mod destination;
mod pdf_proc;

#[cfg(test)]
mod main_tests;

fn main() -> io::Result<()> {
    let result = run_app();
    ratatui::restore();
    result
}

const RESIZE_DEBOUNCE_DELAY: Duration = Duration::from_secs(1);
const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(50);
const SIDEBAR_WIDTH_PERCENT: u16 = 35;

fn run_app() -> io::Result<()> {
    let mut terminal = ratatui::init();
    let mut state = State::new(terminal.size()?);
    let (sender, receiver) = mpsc::channel();

    loop {
        drain_messages(&mut state, &receiver, &sender, &mut terminal)?;
        process_pending_resize(&mut state, &sender);

        terminal.draw(|frame| draw_ui(frame, &mut state))?;

        if state.should_quit {
            break Ok(());
        }

        if event::poll(EVENT_POLL_INTERVAL)? {
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    handle_key_event(&mut state, key, &sender, &mut terminal)?;
                }
                Event::Resize(width, height) => {
                    let _ = update(
                        &mut state,
                        Message::TerminalResized(Size::new(width, height)),
                        &sender,
                    );
                }
                _ => {}
            }
        }
    }
}

struct State {
    destination_manager: DestinationManager,
    destinations_collapsed: bool,
    folder_picker: FolderPicker,
    pdfs_in_folder: Vec<PathBuf>,
    pdf_renders: HashMap<PathBuf, PdfRenderState>,
    terminal_size: Size,
    rendered_pdf_width: u16,
    render_generation: u64,
    resize_debounce_generation: u64,
    pending_render_width: Option<u16>,
    pending_resize_deadline: Option<Instant>,
    selected_pdf_index: usize,
    preview_page_index: usize,
    selected_destination_index: usize,
    move_destination_index: usize,
    focused_panel: FocusedPanel,
    picker: Picker,
    should_quit: bool,
}

enum PdfRenderState {
    Loading,
    Loaded(Vec<PreviewPage>),
    Failed(String),
}

struct PreviewPage {
    page_number: usize,
    preview: StatefulProtocol,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusedPanel {
    PdfList,
    Destinations,
}

impl State {
    fn new(terminal_size: Size) -> Self {
        let picker = default_picker();
        let rendered_pdf_width = calculate_pdf_render_width(terminal_size.width, &picker);

        Self {
            destination_manager: DestinationManager::default(),
            destinations_collapsed: false,
            folder_picker: FolderPicker::default(),
            pdfs_in_folder: Vec::new(),
            pdf_renders: HashMap::new(),
            terminal_size,
            rendered_pdf_width,
            render_generation: 0,
            resize_debounce_generation: 0,
            pending_render_width: None,
            pending_resize_deadline: None,
            selected_pdf_index: 0,
            preview_page_index: 0,
            selected_destination_index: 0,
            move_destination_index: 0,
            focused_panel: FocusedPanel::PdfList,
            picker,
            should_quit: false,
        }
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new(Size::new(100, 40))
    }
}

#[derive(Default)]
struct FolderPicker {
    selected_folder: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum Message {
    AddDestination,
    BeginMoveSelectedPdf,
    DestinationFolderSelected(Option<String>),
    CancelDestination,
    CancelMovePdf,
    MovePdfToSelectedDestination,
    PendingDestinationNameChanged(String),
    RemoveDestination(String),
    SaveDestination,
    SelectFolder,
    FolderSelected(Option<String>),
    ToggleDestinationsCollapsed,
    TerminalResized(Size),
    ApplyPendingResize {
        generation: u64,
        render_width: u16,
    },
    PdfRendered {
        pdf_path: PathBuf,
        generation: u64,
        result: Result<Vec<RenderedPdfPage>, String>,
    },
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Effect {
    None,
    PickDestinationFolder,
    PickSourceFolder,
}

fn update(state: &mut State, message: Message, sender: &Sender<Message>) -> Effect {
    match message {
        Message::AddDestination => Effect::PickDestinationFolder,
        Message::BeginMoveSelectedPdf => {
            if let Some(pdf_path) = selected_pdf_path(state).cloned() {
                begin_destination_move(&mut state.destination_manager, pdf_path);
                state.move_destination_index = 0;
            }

            Effect::None
        }
        Message::DestinationFolderSelected(path) => {
            if let Some(path) = path {
                begin_destination_selection(&mut state.destination_manager, path);
            }
            Effect::None
        }
        Message::CancelDestination => {
            cancel_pending_destination(&mut state.destination_manager);
            Effect::None
        }
        Message::CancelMovePdf => {
            cancel_destination_move(&mut state.destination_manager);
            Effect::None
        }
        Message::MovePdfToSelectedDestination => {
            let destination_name = nth_destination_name(
                &state.destination_manager,
                state.move_destination_index,
            );
            let active_pdf = state.destination_manager.active_move_pdf.clone();

            match (active_pdf, destination_name) {
                (Some(pdf_path), Some(destination_nickname)) => match move_pdf_to_destination(
                    &mut state.destination_manager,
                    &pdf_path,
                    &destination_nickname,
                ) {
                    Ok(_) => {
                        remove_pdf_from_state(state, &pdf_path);
                        Effect::None
                    }
                    Err(error) => {
                        state.destination_manager.error_message = Some(error);
                        Effect::None
                    }
                },
                _ => Effect::None,
            }
        }
        Message::PendingDestinationNameChanged(nickname) => {
            update_pending_destination_name(&mut state.destination_manager, nickname);
            Effect::None
        }
        Message::RemoveDestination(nickname) => {
            if let Err(error) = remove_destination(&mut state.destination_manager, &nickname) {
                state.destination_manager.error_message = Some(error);
            }
            clamp_destination_index(state);
            Effect::None
        }
        Message::SaveDestination => {
            if let Err(error) = save_pending_destination(&mut state.destination_manager) {
                state.destination_manager.error_message = Some(error);
            }

            clamp_destination_index(state);
            Effect::None
        }
        Message::SelectFolder => Effect::PickSourceFolder,
        Message::FolderSelected(path) => {
            if let Some(path) = path {
                load_selected_folder(state, path, sender);
            }
            Effect::None
        }
        Message::ToggleDestinationsCollapsed => {
            state.destinations_collapsed = !state.destinations_collapsed;
            Effect::None
        }
        Message::TerminalResized(size) => {
            state.terminal_size = size;

            let render_width = calculate_pdf_render_width(size.width, &state.picker);

            if render_width != state.rendered_pdf_width
                || state
                    .pending_render_width
                    .is_some_and(|pending| pending != render_width)
            {
                state.resize_debounce_generation += 1;
                state.pending_render_width = Some(render_width);
                state.pending_resize_deadline = Some(Instant::now() + RESIZE_DEBOUNCE_DELAY);
            }

            Effect::None
        }
        Message::ApplyPendingResize {
            generation,
            render_width,
        } => {
            if generation != state.resize_debounce_generation
                || state.pending_render_width != Some(render_width)
            {
                return Effect::None;
            }

            state.pending_resize_deadline = None;
            state.pending_render_width = None;
            state.rendered_pdf_width = render_width;
            state.render_generation += 1;

            if !state.pdfs_in_folder.is_empty() {
                schedule_pdf_renders(state, sender, render_width, state.render_generation);
            }

            Effect::None
        }
        Message::PdfRendered {
            pdf_path,
            generation,
            result,
        } => {
            if generation == state.render_generation {
                let render_state = match result {
                    Ok(images) => PdfRenderState::Loaded(build_preview_pages(&state.picker, images)),
                    Err(error) => PdfRenderState::Failed(error),
                };

                state.pdf_renders.insert(pdf_path, render_state);
            }

            Effect::None
        }
        Message::Quit => {
            state.should_quit = true;
            Effect::None
        }
    }
}

fn load_selected_folder(state: &mut State, selected_folder: String, sender: &Sender<Message>) {
    state.folder_picker.selected_folder = Some(selected_folder.clone());
    state.pdfs_in_folder = get_pdfs_in_folder(&selected_folder);
    state.selected_pdf_index = 0;
    state.preview_page_index = 0;
    state.destination_manager.active_move_pdf = None;
    state.rendered_pdf_width = calculate_pdf_render_width(state.terminal_size.width, &state.picker);
    state.render_generation += 1;

    schedule_pdf_renders(state, sender, state.rendered_pdf_width, state.render_generation);
}

fn schedule_pdf_renders(
    state: &mut State,
    sender: &Sender<Message>,
    render_width: u16,
    generation: u64,
) {
    state.pdf_renders.clear();

    for pdf_path in &state.pdfs_in_folder {
        state
            .pdf_renders
            .insert(pdf_path.clone(), PdfRenderState::Loading);

        let pdf_path = pdf_path.clone();
        let sender = sender.clone();

        std::thread::spawn(move || {
            let result = get_pdf_pages(pdf_path.clone(), render_width).map_err(|error| error.to_string());
            let _ = sender.send(Message::PdfRendered {
                pdf_path,
                generation,
                result,
            });
        });
    }
}

fn build_preview_pages(picker: &Picker, rendered_pages: Vec<RenderedPdfPage>) -> Vec<PreviewPage> {
    rendered_pages
        .into_iter()
        .map(|page| PreviewPage {
            page_number: page.page_number,
            preview: picker.new_resize_protocol(page.image),
        })
        .collect()
}

fn draw_ui(frame: &mut Frame<'_>, state: &mut State) {
    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(2)])
        .split(frame.area());
    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(SIDEBAR_WIDTH_PERCENT),
            Constraint::Percentage(100 - SIDEBAR_WIDTH_PERCENT),
        ])
        .split(root[0]);
    let sidebar = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(if state.destinations_collapsed { 5 } else { 11 }),
            Constraint::Length(5),
            Constraint::Min(10),
        ])
        .split(body[0]);

    frame.render_widget(Block::default().borders(Borders::ALL).title("PDFOrganizer"), frame.area());
    draw_destinations_panel(frame, state, sidebar[0]);
    draw_folder_panel(frame, state, sidebar[1]);
    draw_pdf_list_panel(frame, state, sidebar[2]);
    draw_preview_panel(frame, state, body[1]);
    draw_footer(frame, state, root[1]);

    if let Some(pending_destination) = &state.destination_manager.pending_destination {
        draw_pending_destination_popup(frame, pending_destination);
    } else if state.destination_manager.active_move_pdf.is_some() {
        draw_move_popup(frame, state);
    }
}

fn draw_destinations_panel(frame: &mut Frame<'_>, state: &State, area: Rect) {
    let block = Block::default().borders(Borders::ALL).title("Destinations");
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if state.destinations_collapsed {
        let collapsed = Paragraph::new(vec![
            Line::from("[Space] Show destinations"),
            Line::from(format!(
                "{} saved destination(s)",
                state.destination_manager.destinations.len()
            )),
        ])
        .wrap(Wrap { trim: true });
        frame.render_widget(collapsed, inner);
        return;
    }

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(1), Constraint::Length(2)])
        .split(inner);

    let controls = Paragraph::new(vec![
        Line::from("[A] Add  [D] Remove  [Space] Collapse"),
        Line::from("[Tab] Focus destinations"),
    ]);
    frame.render_widget(controls, sections[0]);

    if state.destination_manager.destinations.is_empty() {
        frame.render_widget(
            Paragraph::new("No destinations added yet.").wrap(Wrap { trim: true }),
            sections[1],
        );
    } else {
        let items = state
            .destination_manager
            .destinations
            .iter()
            .map(|(nickname, path)| {
                ListItem::new(vec![
                    Line::from(Span::styled(
                        nickname.clone(),
                        Style::default().add_modifier(Modifier::BOLD),
                    )),
                    Line::from(path.clone()),
                ])
            })
            .collect::<Vec<_>>();
        let list = List::new(items)
            .highlight_style(selected_style(state.focused_panel == FocusedPanel::Destinations))
            .highlight_symbol(">> ");
        let mut list_state = ListState::default();
        list_state.select(Some(state.selected_destination_index));
        frame.render_stateful_widget(list, sections[1], &mut list_state);
    }

    let status = state
        .destination_manager
        .error_message
        .as_deref()
        .unwrap_or("Ready.");
    let status_style = if state.destination_manager.error_message.is_some() {
        Style::default().fg(Color::LightRed)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    frame.render_widget(
        Paragraph::new(status).style(status_style).wrap(Wrap { trim: true }),
        sections[2],
    );
}

fn draw_folder_panel(frame: &mut Frame<'_>, state: &State, area: Rect) {
    let block = Block::default().borders(Borders::ALL).title("Source folder");
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let folder = state
        .folder_picker
        .selected_folder
        .as_deref()
        .unwrap_or("No folder selected");

    frame.render_widget(
        Paragraph::new(vec![
            Line::from("[F] Select folder"),
            Line::from(folder),
        ])
        .wrap(Wrap { trim: true }),
        inner,
    );
}

fn draw_pdf_list_panel(frame: &mut Frame<'_>, state: &State, area: Rect) {
    let block = Block::default().borders(Borders::ALL).title("PDFs");
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if state.pdfs_in_folder.is_empty() {
        frame.render_widget(
            Paragraph::new(vec![
                Line::from("[Tab] Focus PDFs"),
                Line::from("[M] Move selected PDF"),
                Line::from("No PDFs loaded."),
            ])
            .wrap(Wrap { trim: true }),
            inner,
        );
        return;
    }

    let items = state
        .pdfs_in_folder
        .iter()
        .map(|pdf_path| {
            let status = match state.pdf_renders.get(pdf_path) {
                Some(PdfRenderState::Loading) => "loading",
                Some(PdfRenderState::Loaded(_)) => "ready",
                Some(PdfRenderState::Failed(_)) => "failed",
                None => "queued",
            };
            ListItem::new(Line::from(format!(
                "{} [{}]",
                pdf_display_name(pdf_path),
                status
            )))
        })
        .collect::<Vec<_>>();
    let list = List::new(items)
        .highlight_style(selected_style(state.focused_panel == FocusedPanel::PdfList))
        .highlight_symbol(">> ");
    let mut list_state = ListState::default();
    list_state.select(Some(state.selected_pdf_index));
    frame.render_stateful_widget(list, inner, &mut list_state);
}

fn draw_preview_panel(frame: &mut Frame<'_>, state: &mut State, area: Rect) {
    let selected_pdf = selected_pdf_path(state).cloned();
    let title = selected_pdf
        .as_deref()
        .map(pdf_display_name)
        .unwrap_or("Preview");
    let block = Block::default().borders(Borders::ALL).title(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let Some(pdf_path) = selected_pdf else {
        frame.render_widget(
            Paragraph::new(vec![
                Line::from("[F] Select folder"),
                Line::from("Choose a source folder to start sorting PDFs."),
            ])
            .wrap(Wrap { trim: true }),
            inner,
        );
        return;
    };

    let Some(render_state) = state.pdf_renders.get_mut(&pdf_path) else {
        frame.render_widget(Paragraph::new("Preview is queued."), inner);
        return;
    };

    match render_state {
        PdfRenderState::Loading => {
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from("[M] Move  [Left/Right] Change page"),
                    Line::from("Rendering preview..."),
                ])
                .wrap(Wrap { trim: true }),
                inner,
            );
        }
        PdfRenderState::Failed(error) => {
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from("[M] Move  [Left/Right] Change page"),
                    Line::from(Span::styled(
                        "Failed to render this PDF.",
                        Style::default().fg(Color::LightRed),
                    )),
                    Line::from(error.as_str()),
                ])
                .wrap(Wrap { trim: true }),
                inner,
            );
        }
        PdfRenderState::Loaded(pages) => {
            if pages.is_empty() {
                frame.render_widget(
                    Paragraph::new("No pages were rendered for this PDF."),
                    inner,
                );
                return;
            }

            if state.preview_page_index >= pages.len() {
                state.preview_page_index = pages.len().saturating_sub(1);
            }

            let layout = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(2), Constraint::Min(1)])
                .split(inner);
            let page_count = pages.len();
            let page = &mut pages[state.preview_page_index];
            let image_block = Block::default()
                .borders(Borders::ALL)
                .title(format!(
                    "Page {} of {}",
                    page.page_number,
                    page_count
                ));
            let image_inner = image_block.inner(layout[1]);

            frame.render_widget(
                Paragraph::new(vec![
                    Line::from("[M] Move  [Left/Right] Change page  [Up/Down] Select PDF"),
                    Line::from(format!("{page_count} page(s) rendered")),
                ])
                .wrap(Wrap { trim: true }),
                layout[0],
            );
            frame.render_widget(image_block, layout[1]);

            if image_inner.width > 1 && image_inner.height > 1 {
                frame.render_widget(Clear, image_inner);
                frame.render_stateful_widget(
                    StatefulImage::new().resize(Resize::Fit(None)),
                    image_inner,
                    &mut page.preview,
                );
            }
        }
    }
}

fn draw_footer(frame: &mut Frame<'_>, state: &State, area: Rect) {
    let help = if state.destination_manager.pending_destination.is_some() {
        "[Type] Enter destination name  [Enter] Save  [Esc] Cancel"
    } else if state.destination_manager.active_move_pdf.is_some() {
        "[Up/Down] Select destination  [Enter] Move  [Esc] Cancel"
    } else {
        "[Q] Quit  [Tab] Switch focus  [A] Add destination  [D] Remove destination  [F] Select folder  [M] Move selected PDF"
    };

    frame.render_widget(
        Paragraph::new(help)
            .style(Style::default().fg(Color::DarkGray))
            .wrap(Wrap { trim: true }),
        area,
    );
}

fn draw_pending_destination_popup(frame: &mut Frame<'_>, pending_destination: &PendingDestination) {
    let area = centered_rect(70, 35, frame.area());
    let block = Block::default()
        .borders(Borders::ALL)
        .title("[Enter] Save destination");
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    frame.render_widget(
        Paragraph::new(vec![
            Line::from("Selected destination folder:"),
            Line::from(pending_destination.path.as_str()),
            Line::from(""),
            Line::from("Destination name:"),
            Line::from(format!("{}_", pending_destination.nickname)),
            Line::from(""),
            Line::from("[Enter] Save  [Esc] Cancel  [Backspace] Delete"),
        ])
        .wrap(Wrap { trim: true }),
        inner,
    );
}

fn draw_move_popup(frame: &mut Frame<'_>, state: &State) {
    let area = centered_rect(60, 45, frame.area());
    let block = Block::default()
        .borders(Borders::ALL)
        .title("[Enter] Move selected PDF");
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);

    let entries = state
        .destination_manager
        .destinations
        .iter()
        .map(|(nickname, path)| ListItem::new(Line::from(format!("{nickname} -> {path}"))))
        .collect::<Vec<_>>();

    if entries.is_empty() {
        frame.render_widget(
            Paragraph::new(vec![
                Line::from("Add at least one destination before moving this PDF."),
                Line::from(""),
                Line::from("[Esc] Cancel"),
            ])
            .wrap(Wrap { trim: true }),
            inner,
        );
        return;
    }

    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(1)])
        .split(inner);
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(
                state
                    .destination_manager
                    .active_move_pdf
                    .as_deref()
                    .map(pdf_display_name)
                    .unwrap_or("Selected PDF"),
            ),
            Line::from("[Up/Down] Select destination  [Enter] Move  [Esc] Cancel"),
        ]),
        layout[0],
    );

    let list = List::new(entries)
        .highlight_style(selected_style(true))
        .highlight_symbol(">> ");
    let mut list_state = ListState::default();
    list_state.select(Some(state.move_destination_index));
    frame.render_stateful_widget(list, layout[1], &mut list_state);
}

fn handle_key_event(
    state: &mut State,
    key: KeyEvent,
    sender: &Sender<Message>,
    terminal: &mut ratatui::DefaultTerminal,
) -> io::Result<()> {
    let message = if state.destination_manager.pending_destination.is_some() {
        handle_pending_destination_key(state, key)
    } else if state.destination_manager.active_move_pdf.is_some() {
        handle_move_popup_key(state, key)
    } else {
        handle_global_key(state, key)
    };

    if let Some(message) = message {
        let effect = update(state, message, sender);
        handle_effect(effect, state, sender, terminal)?;
    }

    Ok(())
}

fn handle_pending_destination_key(state: &State, key: KeyEvent) -> Option<Message> {
    let pending_destination = state.destination_manager.pending_destination.as_ref()?;
    let mut nickname = pending_destination.nickname.clone();

    match key.code {
        KeyCode::Esc => Some(Message::CancelDestination),
        KeyCode::Enter => Some(Message::SaveDestination),
        KeyCode::Backspace => {
            nickname.pop();
            Some(Message::PendingDestinationNameChanged(nickname))
        }
        KeyCode::Char(c)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            nickname.push(c);
            Some(Message::PendingDestinationNameChanged(nickname))
        }
        _ => None,
    }
}

fn handle_move_popup_key(state: &mut State, key: KeyEvent) -> Option<Message> {
    let destination_count = state.destination_manager.destinations.len();

    match key.code {
        KeyCode::Esc => Some(Message::CancelMovePdf),
        KeyCode::Enter => Some(Message::MovePdfToSelectedDestination),
        KeyCode::Up => {
            if state.move_destination_index > 0 {
                state.move_destination_index -= 1;
            }
            None
        }
        KeyCode::Down => {
            if destination_count > 0 && state.move_destination_index + 1 < destination_count {
                state.move_destination_index += 1;
            }
            None
        }
        _ => None,
    }
}

fn handle_global_key(state: &mut State, key: KeyEvent) -> Option<Message> {
    match key.code {
        KeyCode::Char('q') => Some(Message::Quit),
        KeyCode::Char('a') => Some(Message::AddDestination),
        KeyCode::Char('d') => selected_destination_name(state).map(Message::RemoveDestination),
        KeyCode::Char('f') => Some(Message::SelectFolder),
        KeyCode::Char('m') => Some(Message::BeginMoveSelectedPdf),
        KeyCode::Char(' ') => Some(Message::ToggleDestinationsCollapsed),
        KeyCode::Tab => {
            state.focused_panel = match state.focused_panel {
                FocusedPanel::PdfList => FocusedPanel::Destinations,
                FocusedPanel::Destinations => FocusedPanel::PdfList,
            };
            None
        }
        KeyCode::Up => {
            match state.focused_panel {
                FocusedPanel::PdfList => move_pdf_selection_up(state),
                FocusedPanel::Destinations => move_destination_selection_up(state),
            }
            None
        }
        KeyCode::Down => {
            match state.focused_panel {
                FocusedPanel::PdfList => move_pdf_selection_down(state),
                FocusedPanel::Destinations => move_destination_selection_down(state),
            }
            None
        }
        KeyCode::Left => {
            if state.preview_page_index > 0 {
                state.preview_page_index -= 1;
            }
            None
        }
        KeyCode::Right => {
            if let Some(page_count) = selected_pdf_page_count(state)
                && state.preview_page_index + 1 < page_count
            {
                state.preview_page_index += 1;
            }
            None
        }
        _ => None,
    }
}

fn handle_effect(
    effect: Effect,
    state: &mut State,
    sender: &Sender<Message>,
    terminal: &mut ratatui::DefaultTerminal,
) -> io::Result<()> {
    let follow_up = match effect {
        Effect::None => None,
        Effect::PickDestinationFolder => Some(Message::DestinationFolderSelected(
            pick_folder_with_terminal_suspend(terminal)?.map(|path| path.display().to_string()),
        )),
        Effect::PickSourceFolder => Some(Message::FolderSelected(
            pick_folder_with_terminal_suspend(terminal)?.map(|path| path.display().to_string()),
        )),
    };

    if let Some(message) = follow_up {
        let chained_effect = update(state, message, sender);
        if chained_effect != Effect::None {
            handle_effect(chained_effect, state, sender, terminal)?;
        }
    }

    Ok(())
}

fn pick_folder_with_terminal_suspend(
    terminal: &mut ratatui::DefaultTerminal,
) -> io::Result<Option<PathBuf>> {
    ratatui::restore();
    let result = rfd::FileDialog::new().pick_folder();
    *terminal = ratatui::init();
    terminal.clear()?;
    Ok(result)
}

fn remove_pdf_from_state(state: &mut State, pdf_path: &Path) {
    state.pdfs_in_folder.retain(|path| path != pdf_path);
    state.pdf_renders.remove(pdf_path);
    clamp_pdf_index(state);
    state.preview_page_index = 0;
}

fn process_pending_resize(state: &mut State, sender: &Sender<Message>) {
    if let Some(deadline) = state.pending_resize_deadline
        && Instant::now() >= deadline
    {
        let _ = update(
            state,
            Message::ApplyPendingResize {
                generation: state.resize_debounce_generation,
                render_width: state.pending_render_width.unwrap_or(state.rendered_pdf_width),
            },
            sender,
        );
    }
}

fn drain_messages(
    state: &mut State,
    receiver: &Receiver<Message>,
    sender: &Sender<Message>,
    terminal: &mut ratatui::DefaultTerminal,
) -> io::Result<()> {
    while let Ok(message) = receiver.try_recv() {
        let effect = update(state, message, sender);
        handle_effect(effect, state, sender, terminal)?;
    }

    Ok(())
}

fn selected_pdf_path(state: &State) -> Option<&PathBuf> {
    state.pdfs_in_folder.get(state.selected_pdf_index)
}

fn selected_destination_name(state: &State) -> Option<String> {
    nth_destination_name(&state.destination_manager, state.selected_destination_index)
}

fn nth_destination_name(destination_manager: &DestinationManager, index: usize) -> Option<String> {
    destination_manager
        .destinations
        .iter()
        .nth(index)
        .map(|(nickname, _)| nickname.clone())
}

fn selected_pdf_page_count(state: &State) -> Option<usize> {
    let pdf_path = selected_pdf_path(state)?;
    match state.pdf_renders.get(pdf_path) {
        Some(PdfRenderState::Loaded(pages)) => Some(pages.len()),
        _ => None,
    }
}

fn move_pdf_selection_up(state: &mut State) {
    if state.selected_pdf_index > 0 {
        state.selected_pdf_index -= 1;
        state.preview_page_index = 0;
    }
}

fn move_pdf_selection_down(state: &mut State) {
    if state.selected_pdf_index + 1 < state.pdfs_in_folder.len() {
        state.selected_pdf_index += 1;
        state.preview_page_index = 0;
    }
}

fn move_destination_selection_up(state: &mut State) {
    if state.selected_destination_index > 0 {
        state.selected_destination_index -= 1;
    }
}

fn move_destination_selection_down(state: &mut State) {
    if state.selected_destination_index + 1 < state.destination_manager.destinations.len() {
        state.selected_destination_index += 1;
    }
}

fn clamp_pdf_index(state: &mut State) {
    if state.selected_pdf_index >= state.pdfs_in_folder.len() {
        state.selected_pdf_index = state.pdfs_in_folder.len().saturating_sub(1);
    }
}

fn clamp_destination_index(state: &mut State) {
    if state.selected_destination_index >= state.destination_manager.destinations.len() {
        state.selected_destination_index = state.destination_manager.destinations.len().saturating_sub(1);
    }
}

fn selected_style(is_focused: bool) -> Style {
    let base = Style::default().add_modifier(Modifier::BOLD);
    if is_focused {
        base.fg(Color::Black).bg(Color::Cyan)
    } else {
        base.fg(Color::Yellow)
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let popup_width = area.width.saturating_mul(percent_x).saturating_div(100).max(10);
    let popup_height = area.height.saturating_mul(percent_y).saturating_div(100).max(5);
    Rect::new(
        area.x + area.width.saturating_sub(popup_width) / 2,
        area.y + area.height.saturating_sub(popup_height) / 2,
        popup_width.min(area.width),
        popup_height.min(area.height),
    )
}

#[cfg(test)]
fn default_picker() -> Picker {
    Picker::halfblocks()
}

#[cfg(not(test))]
fn default_picker() -> Picker {
    Picker::from_query_stdio().unwrap_or_else(|_| Picker::halfblocks())
}

fn pdf_display_name(pdf_path: &Path) -> &str {
    pdf_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("Unnamed PDF")
}

fn calculate_pdf_render_width(terminal_width: u16, picker: &Picker) -> u16 {
    let preview_columns = terminal_width
        .saturating_mul(100 - SIDEBAR_WIDTH_PERCENT)
        .saturating_div(100)
        .saturating_sub(6)
        .max(1);
    preview_columns.saturating_mul(picker.font_size().0.max(1))
}
