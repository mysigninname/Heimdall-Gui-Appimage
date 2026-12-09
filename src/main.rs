use std::{
    env,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

use eframe::egui;

enum ProcessEvent {
    Output(String),
    Finished { success: bool, code: Option<i32> },
}

struct HeimdallApp {
    arguments: String,
    output: String,
    status: String,
    busy: bool,
    receiver: Option<Receiver<ProcessEvent>>,
    pending_flash: Option<Vec<String>>,
    flash_confirmation: String,
}

impl Default for HeimdallApp {
    fn default() -> Self {
        Self {
            arguments: "detect".to_owned(),
            output: "Choose an action or run a Heimdall command. Output will appear here.".to_owned(),
            status: "Ready".to_owned(),
            busy: false,
            receiver: None,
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

fn parse_arguments(input: &str) -> Vec<String> {
    input
        .lines()
        .map(str::trim)
        .filter(|argument| !argument.is_empty())
        .map(str::to_owned)
        .collect()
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
        "Heimdall",
        options,
        Box::new(|_creation_context| Ok(Box::<HeimdallApp>::default())),
    )
}

impl eframe::App for HeimdallApp {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive_process_events();
        if self.busy {
            context.request_repaint_after(std::time::Duration::from_millis(100));
        }

        egui::TopBottomPanel::top("header").show(context, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Heimdall");
                ui.label("Samsung device tools");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(&self.status);
                    if self.busy {
                        ui.spinner();
                    }
                });
            });
        });

        egui::CentralPanel::default().show(context, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let detect = ui.add_enabled(!self.busy, egui::Button::new("Detect device"));
                let version = ui.add_enabled(!self.busy, egui::Button::new("Show version"));
                if detect.clicked() {
                    self.run(vec!["detect".to_owned()]);
                }
                if version.clicked() {
                    self.run(vec!["version".to_owned()]);
                }
            });

            ui.add_space(12.0);
            ui.label("Command arguments (one argument per line)");
            ui.add_enabled(
                !self.busy,
                egui::TextEdit::multiline(&mut self.arguments)
                    .desired_rows(4)
                    .hint_text("detect"),
            );
            ui.horizontal(|ui| {
                let run = ui.add_enabled(!self.busy, egui::Button::new("Run command"));
                ui.label("Arguments are passed directly to Heimdall; no shell is used.");
                if run.clicked() {
                    let arguments = parse_arguments(&self.arguments);
                    self.run(arguments);
                }
            });

            ui.add_space(8.0);
            ui.colored_label(
                egui::Color32::from_rgb(235, 180, 90),
                "Flashing can permanently damage your device. Verify every argument and firmware file before proceeding.",
            );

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
    use super::{parse_arguments, requires_flash_confirmation};

    #[test]
    fn parses_one_argument_per_nonempty_line() {
        assert_eq!(
            parse_arguments("flash\n--repartition\n\n--pit\n  layout.pit  \n"),
            vec![
                "flash".to_owned(),
                "--repartition".to_owned(),
                "--pit".to_owned(),
                "layout.pit".to_owned()
            ]
        );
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
