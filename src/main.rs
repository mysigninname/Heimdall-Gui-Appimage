use std::{
    env,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

use eframe::egui;

fn app_version() -> &'static str {
    option_env!("HEIMDALL_GUI_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

enum ProcessEvent {
    Output(String),
    Finished { success: bool, code: Option<i32> },
}

enum MetadataEvent {
    Help(Result<Vec<CommandHelp>, String>),
    Version(Result<String, String>),
    Finished,
}

#[derive(Clone)]
struct CommandHelp {
    name: String,
    details: String,
}

struct HeimdallApp {
    action: String,
    action_search: String,
    arguments: String,
    output: String,
    status: String,
    busy: bool,
    receiver: Option<Receiver<ProcessEvent>>,
    metadata_receiver: Option<Receiver<MetadataEvent>>,
    commands: Vec<CommandHelp>,
    cli_version: Option<String>,
    metadata_error: Option<String>,
    pending_flash: Option<Vec<String>>,
    flash_confirmation: String,
}

impl Default for HeimdallApp {
    fn default() -> Self {
        Self {
            action: "detect".to_owned(),
            action_search: String::new(),
            arguments: String::new(),
            output: "Choose an action or run a Heimdall command. Output will appear here.".to_owned(),
            status: "Ready".to_owned(),
            busy: false,
            receiver: None,
            metadata_receiver: None,
            commands: Vec::new(),
            cli_version: None,
            metadata_error: None,
            pending_flash: None,
            flash_confirmation: String::new(),
        }
    }
}

impl HeimdallApp {
    fn run(&mut self, arguments: Vec<String>) {
        if self.busy || arguments.is_empty() {
            return;
        }

        if requires_flash_confirmation(&arguments) {
            self.pending_flash = Some(arguments);
            self.flash_confirmation.clear();
            return;
        }

        self.start_process(arguments);
    }

    fn start_process(&mut self, arguments: Vec<String>) {
        let binary = env::var_os("HEIMDALL_BIN").unwrap_or_else(|| "heimdall".into());
        let (sender, receiver) = mpsc::channel();
        self.receiver = Some(receiver);
        self.output.clear();
        self.status = format!("Running heimdall {}", arguments.join(" "));
        self.busy = true;

        thread::spawn(move || {
            let child = Command::new(binary)
                .args(&arguments)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn();

            let mut child = match child {
                Ok(child) => child,
                Err(error) => {
                    let _ = sender.send(ProcessEvent::Output(format!(
                        "Could not start Heimdall: {error}\n"
                    )));
                    let _ = sender.send(ProcessEvent::Finished {
                        success: false,
                        code: None,
                    });
                    return;
                }
            };

            let stdout_thread = child.stdout.take().map(|stdout| {
                let sender = sender.clone();
                thread::spawn(move || forward_output(BufReader::new(stdout), sender))
            });
            let stderr_thread = child.stderr.take().map(|stderr| {
                let sender = sender.clone();
                thread::spawn(move || forward_output(BufReader::new(stderr), sender))
            });

            let result = child.wait();
            if let Some(reader) = stdout_thread {
                let _ = reader.join();
            }
            if let Some(reader) = stderr_thread {
                let _ = reader.join();
            }

            match result {
                Ok(status) => {
                    let _ = sender.send(ProcessEvent::Finished {
                        success: status.success(),
                        code: status.code(),
                    });
                }
                Err(error) => {
                    let _ = sender.send(ProcessEvent::Output(format!(
                        "Could not wait for Heimdall: {error}\n"
                    )));
                    let _ = sender.send(ProcessEvent::Finished {
                        success: false,
                        code: None,
                    });
                }
            }
        });
    }

    fn query_cli_metadata(&mut self) {
        let binary = env::var_os("HEIMDALL_BIN").unwrap_or_else(|| "heimdall".into());
        let (sender, receiver) = mpsc::channel();
        self.metadata_receiver = Some(receiver);

        thread::spawn(move || {
            let help = Command::new(&binary).output().map_err(|error| {
                format!("Could not read Heimdall command help: {error}")
            }).and_then(|output| {
                let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
                text.push_str(&String::from_utf8_lossy(&output.stderr));
                let commands = parse_command_help(&text);
                if commands.is_empty() {
                    Err("The Heimdall binary returned no command help.".to_owned())
                } else {
                    Ok(commands)
                }
            });
            let _ = sender.send(MetadataEvent::Help(help));

            let version = Command::new(binary)
                .arg("version")
                .output()
                .map_err(|error| format!("Could not read Heimdall CLI version: {error}"))
                .and_then(|output| {
                    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                    if output.status.success() && !text.is_empty() {
                        Ok(text)
                    } else {
                        Err("Heimdall did not return a CLI version.".to_owned())
                    }
                });
            let _ = sender.send(MetadataEvent::Version(version));
            let _ = sender.send(MetadataEvent::Finished);
        });
    }

    fn receive_metadata(&mut self) {
        loop {
            let event = self
                .metadata_receiver
                .as_ref()
                .and_then(|receiver| receiver.try_recv().ok());
            let Some(event) = event else {
                break;
            };
            match event {
                MetadataEvent::Help(Ok(commands)) => {
                    if !commands.iter().any(|command| command.name == self.action) {
                        if let Some(command) = commands.iter().find(|command| command.name == "detect")
                        {
                            self.action.clone_from(&command.name);
                        } else if let Some(command) = commands.first() {
                            self.action.clone_from(&command.name);
                        }
                    }
                    self.commands = commands;
                }
                MetadataEvent::Help(Err(error)) | MetadataEvent::Version(Err(error)) => {
                    self.metadata_error = Some(error);
                }
                MetadataEvent::Version(Ok(version)) => self.cli_version = Some(version),
                MetadataEvent::Finished => {
                    let _ = self.metadata_receiver.take();
                    break;
                }
            }
        }
    }

    fn receive_process_events(&mut self) {
        loop {
            let event = self.receiver.as_ref().and_then(|receiver| receiver.try_recv().ok());
            let Some(event) = event else {
                break;
            };
            match event {
                ProcessEvent::Output(line) => self.output.push_str(&line),
                ProcessEvent::Finished { success, code } => {
                    self.busy = false;
                    self.status = match (success, code) {
                        (true, Some(code)) => format!("Completed successfully (exit {code})"),
                        (false, Some(code)) => format!("Failed (exit {code})"),
                        (false, None) => "Failed to run Heimdall".to_owned(),
                        (true, None) => "Completed successfully".to_owned(),
                    };
                    let _ = self.receiver.take();
                    break;
                }
            }
        }
    }
}

fn parse_command_help(input: &str) -> Vec<CommandHelp> {
    let mut commands = Vec::new();
    let mut current: Option<CommandHelp> = None;
    for line in input.lines() {
        if let Some(name) = line.strip_prefix("Action: ") {
            if let Some(command) = current.take() {
                commands.push(command);
            }
            current = Some(CommandHelp {
                name: name.trim().to_owned(),
                details: format!("{line}\n"),
            });
        } else if let Some(command) = current.as_mut() {
            command.details.push_str(line);
            command.details.push('\n');
        }
    }
    if let Some(command) = current {
        commands.push(command);
    }
    commands
}

fn parse_arguments(input: &str) -> Vec<String> {
    input
        .lines()
        .filter(|argument| !argument.is_empty())
        .map(str::to_owned)
        .collect()
}

fn compose_arguments(action: &str, input: &str) -> Vec<String> {
    let action = action.trim();
    if action.is_empty() {
        return Vec::new();
    }
    let mut arguments = vec![action.to_owned()];
    arguments.extend(parse_arguments(input));
    arguments
}

fn requires_flash_confirmation(arguments: &[String]) -> bool {
    arguments.first().is_some_and(|command| command == "flash")
}

fn forward_output<R: BufRead>(reader: R, sender: Sender<ProcessEvent>) {
    for line in reader.lines() {
        match line {
            Ok(line) => {
                if sender.send(ProcessEvent::Output(format!("{line}\n"))).is_err() {
                    return;
                }
            }
            Err(error) => {
                let _ = sender.send(ProcessEvent::Output(format!(
                    "Could not read Heimdall output: {error}\n"
                )));
                return;
            }
        }
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions::default();
    eframe::run_native(
        &format!("Heimdall {}", app_version()),
        options,
        Box::new(|_creation_context| {
            let mut app = HeimdallApp::default();
            app.query_cli_metadata();
            Ok(Box::new(app))
        }),
    )
}

impl eframe::App for HeimdallApp {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive_metadata();
        self.receive_process_events();
        if self.busy || self.metadata_receiver.is_some() {
            context.request_repaint_after(std::time::Duration::from_millis(100));
        }

        egui::TopBottomPanel::top("header").show(context, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Heimdall");
                ui.label(format!("GUI v{}", app_version()));
                ui.separator();
                ui.label(format!(
                    "CLI {}",
                    self.cli_version.as_deref().unwrap_or("checking…")
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(&self.status);
                    if self.busy {
                        ui.spinner();
                    }
                });
            });
        });

        egui::SidePanel::left("commands")
            .resizable(true)
            .default_width(185.0)
            .show(context, |ui| {
                ui.heading("CLI actions");
                ui.label("Loaded from Heimdall help");
                ui.text_edit_singleline(&mut self.action_search);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let search = self.action_search.to_lowercase();
                    let actions: Vec<String> = self
                        .commands
                        .iter()
                        .filter(|command| command.name.to_lowercase().contains(&search))
                        .map(|command| command.name.clone())
                        .collect();
                    for action in actions {
                        if ui
                            .selectable_label(self.action == action, &action)
                            .clicked()
                        {
                            self.action = action;
                        }
                    }
                });
                if self.commands.is_empty() {
                    ui.label("Loading command help…");
                }
            });

        egui::CentralPanel::default().show(context, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let detect = ui.add_enabled(
                    !self.busy,
                    egui::Button::new("Detect device").selected(self.action == "detect"),
                );
                let version = ui.add_enabled(
                    !self.busy,
                    egui::Button::new("Show CLI version").selected(self.action == "version"),
                );
                if detect.clicked() {
                    self.action = "detect".to_owned();
                    self.arguments.clear();
                    let arguments = compose_arguments(&self.action, &self.arguments);
                    self.run(arguments);
                }
                if version.clicked() {
                    self.action = "version".to_owned();
                    self.arguments.clear();
                    let arguments = compose_arguments(&self.action, &self.arguments);
                    self.run(arguments);
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("Action");
                ui.text_edit_singleline(&mut self.action);
                ui.label("Edit this to run any current or future CLI action.");
            });

            ui.horizontal(|ui| {
                ui.label("Command options and values — one argv item per line");
                ui.label("No shell parsing or expansion is performed.");
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Run action"))
                    .clicked()
                {
                    self.run(compose_arguments(&self.action, &self.arguments));
                }
            });
            ui.add_enabled(
                !self.busy,
                egui::TextEdit::multiline(&mut self.arguments)
                    .desired_rows(3)
                    .hint_text("--verbose\n--pit\n/path/to/pit file.pit"),
            );

            ui.add_space(8.0);
            ui.colored_label(
                egui::Color32::from_rgb(235, 180, 90),
                "Flashing can permanently damage your device. Verify the device, every argument, and every firmware file before proceeding.",
            );

            ui.add_space(8.0);
            ui.heading(format!("Heimdall {} command help", self.action));
            let command_help = self
                .commands
                .iter()
                .find(|command| command.name == self.action);
            egui::ScrollArea::vertical()
                .id_salt("action-help")
                .max_height(180.0)
                .show(ui, |ui| {
                    if let Some(command) = command_help {
                        ui.monospace(&command.details);
                    } else if let Some(error) = &self.metadata_error {
                        ui.colored_label(egui::Color32::LIGHT_RED, error);
                        ui.label("Enter an action manually above; its arguments are still passed through.");
                    } else {
                        ui.label("Loading the complete action and option list from the bundled CLI…");
                    }
                });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.heading("Output");
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Clear"))
                    .clicked()
                {
                    self.output.clear();
                }
            });
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.output)
                            .desired_width(f32::INFINITY)
                            .interactive(false)
                            .font(egui::TextStyle::Monospace),
                    );
                });
        });

        if self.pending_flash.is_some() {
            let mut dialog_open = true;
            let mut confirmed = false;
            let mut cancelled = false;
            egui::Window::new("Confirm firmware flash")
                .collapsible(false)
                .resizable(false)
                .open(&mut dialog_open)
                .show(context, |ui| {
                    ui.label("Flashing firmware can permanently damage or brick your device.");
                    ui.label("Confirm that the target device and every selected file are correct.");
                    ui.label("Type FLASH below to enable this command.");
                    ui.text_edit_singleline(&mut self.flash_confirmation);
                    ui.add_enabled_ui(self.flash_confirmation == "FLASH", |ui| {
                        if ui.button("Flash device").clicked() {
                            confirmed = true;
                        }
                    });
                    if ui.button("Cancel").clicked() {
                        cancelled = true;
                    }
                });

            if confirmed {
                self.flash_confirmation.clear();
                if let Some(arguments) = self.pending_flash.take() {
                    self.start_process(arguments);
                }
            } else if cancelled || !dialog_open {
                self.pending_flash = None;
                self.flash_confirmation.clear();
            }
        }

    }
}

#[cfg(test)]
mod tests {
    use super::{
        compose_arguments, parse_arguments, parse_command_help, requires_flash_confirmation,
    };

    #[test]
    fn preserves_every_nonempty_argument_line() {
        assert_eq!(
            parse_arguments("--repartition\n\n--pit\n  layout.pit  \n"),
            vec![
                "--repartition".to_owned(),
                "--pit".to_owned(),
                "  layout.pit  ".to_owned()
            ]
        );
    }

    #[test]
    fn composes_action_and_unmodified_arguments() {
        assert_eq!(
            compose_arguments(" flash ", "--pit\nfirmware file.pit\n--verbose"),
            vec![
                "flash".to_owned(),
                "--pit".to_owned(),
                "firmware file.pit".to_owned(),
                "--verbose".to_owned()
            ]
        );
        assert!(compose_arguments("  ", "--verbose").is_empty());
    }

    #[test]
    fn parses_all_action_blocks_from_upstream_help() {
        let help = "Usage: heimdall <action>\n\n\
            Action: close-pc-screen\nArguments: [--no-reboot]\nDescription: Close screen.\n\n\
            Action: detect\nArguments: [--verbose]\nDescription: Detect device.\n\n\
            Action: download-pit\nArguments: --output <filename>\nDescription: Download PIT.\n\n\
            Action: flash\nArguments: [--<partition> <filename>]\nDescription: Flash files.\n\n\
            Action: help\nDescription: Display help.\n\n\
            Action: info\nDescription: Display information.\n\n\
            Action: print-pit\nArguments: [--file <filename>]\nDescription: Print PIT.\n\n\
            Action: version\nDescription: Display version.\n";
        let commands = parse_command_help(help);
        assert_eq!(
            commands
                .iter()
                .map(|command| command.name.as_str())
                .collect::<Vec<_>>(),
            [
                "close-pc-screen",
                "detect",
                "download-pit",
                "flash",
                "help",
                "info",
                "print-pit",
                "version"
            ]
        );
        assert!(commands[3].details.contains("[--<partition> <filename>]"));
        assert!(commands[6].details.contains("--file <filename>"));
    }

    #[test]
    fn flash_command_requires_confirmation() {
        assert!(requires_flash_confirmation(&[
            "flash".to_owned(),
            "--repartition".to_owned()
        ]));
        assert!(!requires_flash_confirmation(&["detect".to_owned()]));
        assert!(!requires_flash_confirmation(&[]));
    }
}
