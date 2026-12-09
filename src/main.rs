use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
};

use eframe::egui;
use flate2::{write::GzEncoder, Compression};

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

#[derive(Clone)]
struct SupportedDevice {
    manufacturer: String,
    name: String,
    product_code: String,
}

#[derive(Clone)]
struct PartitionFileInput {
    partition_id: String,
    path: String,
}

struct PackageInput {
    firmware_name: String,
    firmware_version: String,
    platform_name: String,
    platform_version: String,
    developers: String,
    homepage: String,
    donation_url: String,
    devices: Vec<SupportedDevice>,
    pit_path: String,
    repartition: bool,
    no_reboot: bool,
    files: Vec<PartitionFileInput>,
    output_path: String,
}

struct PackageFile {
    partition_id: Option<u32>,
    path: PathBuf,
    archive_name: String,
}

struct PackagePlan {
    output_path: PathBuf,
    firmware_xml: String,
    pit: PackageFile,
    files: Vec<PackageFile>,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum AppTab {
    Cli,
    CreatePackage,
    Utilities,
}

struct PackageForm {
    firmware_name: String,
    firmware_version: String,
    platform_name: String,
    platform_version: String,
    developers: Vec<String>,
    new_developer: String,
    homepage: String,
    donation_url: String,
    devices: Vec<SupportedDevice>,
    device_manufacturer: String,
    device_name: String,
    device_product_code: String,
    pit_path: String,
    repartition: bool,
    no_reboot: bool,
    files: Vec<PartitionFileInput>,
    new_partition_id: String,
    new_file_path: String,
    output_path: String,
    status: String,
    busy: bool,
    receiver: Option<Receiver<Result<PathBuf, String>>>,
}

impl Default for PackageForm {
    fn default() -> Self {
        Self {
            firmware_name: String::new(),
            firmware_version: String::new(),
            platform_name: "Android".to_owned(),
            platform_version: String::new(),
            developers: Vec::new(),
            new_developer: String::new(),
            homepage: String::new(),
            donation_url: String::new(),
            devices: Vec::new(),
            device_manufacturer: String::new(),
            device_name: String::new(),
            device_product_code: String::new(),
            pit_path: String::new(),
            repartition: false,
            no_reboot: false,
            files: Vec::new(),
            new_partition_id: String::new(),
            new_file_path: String::new(),
            output_path: "heimdall-firmware.tar.gz".to_owned(),
            status: "Fill in the firmware information, PIT, and at least one partition file."
                .to_owned(),
            busy: false,
            receiver: None,
        }
    }
}

struct HeimdallApp {
    active_tab: AppTab,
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
    package: PackageForm,
    utility_pit_destination: String,
    utility_pit_file: String,
}

impl Default for HeimdallApp {
    fn default() -> Self {
        Self {
            active_tab: AppTab::Cli,
            action: "detect".to_owned(),
            action_search: String::new(),
            arguments: String::new(),
            output: "Choose an action or run a Heimdall command. Output will appear here."
                .to_owned(),
            status: "Ready".to_owned(),
            busy: false,
            receiver: None,
            metadata_receiver: None,
            commands: Vec::new(),
            cli_version: None,
            metadata_error: None,
            pending_flash: None,
            flash_confirmation: String::new(),
            package: PackageForm::default(),
            utility_pit_destination: String::new(),
            utility_pit_file: String::new(),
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
            let help = Command::new(&binary)
                .output()
                .map_err(|error| format!("Could not read Heimdall command help: {error}"))
                .and_then(|output| {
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
                        if let Some(command) =
                            commands.iter().find(|command| command.name == "detect")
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
            let event = self
                .receiver
                .as_ref()
                .and_then(|receiver| receiver.try_recv().ok());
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

    fn start_package_build(&mut self) {
        let input = self.package.to_input();
        let plan = match validate_package_input(&input) {
            Ok(plan) => plan,
            Err(error) => {
                self.package.status = error;
                return;
            }
        };

        let (sender, receiver) = mpsc::channel();
        self.package.receiver = Some(receiver);
        self.package.busy = true;
        self.package.status = "Creating the firmware package…".to_owned();
        thread::spawn(move || {
            let _ = sender.send(build_firmware_package(plan));
        });
    }

    fn receive_package_events(&mut self) {
        let result = match self.package.receiver.as_ref() {
            Some(receiver) => match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(
                    "Package creation stopped before reporting a result.".to_owned(),
                )),
            },
            None => None,
        };

        if let Some(result) = result {
            self.package.busy = false;
            self.package.receiver = None;
            self.package.status = match result {
                Ok(path) => format!("Created {}", path.display()),
                Err(error) => error,
            };
        }
    }
}

impl PackageForm {
    fn to_input(&self) -> PackageInput {
        PackageInput {
            firmware_name: self.firmware_name.clone(),
            firmware_version: self.firmware_version.clone(),
            platform_name: self.platform_name.clone(),
            platform_version: self.platform_version.clone(),
            developers: self.developers.join("\n"),
            homepage: self.homepage.clone(),
            donation_url: self.donation_url.clone(),
            devices: self.devices.clone(),
            pit_path: self.pit_path.clone(),
            repartition: self.repartition,
            no_reboot: self.no_reboot,
            files: self.files.clone(),
            output_path: self.output_path.clone(),
        }
    }
}

fn required_text(value: &str, label: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        Err(format!("{label} is required."))
    } else {
        validate_xml_text(value, label)?;
        Ok(value.to_owned())
    }
}

fn validate_xml_text(value: &str, label: &str) -> Result<(), String> {
    if value.chars().any(|character| {
        !matches!(character, '\u{9}' | '\u{a}' | '\u{d}')
            && !(('\u{20}'..='\u{d7ff}').contains(&character)
                || ('\u{e000}'..='\u{fffd}').contains(&character)
                || ('\u{10000}'..='\u{10ffff}').contains(&character))
    }) {
        return Err(format!(
            "{label} contains a character that XML 1.0 does not allow."
        ));
    }
    Ok(())
}

fn xml_escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

fn append_xml_element(xml: &mut String, name: &str, value: &str) {
    xml.push_str("  <");
    xml.push_str(name);
    xml.push('>');
    xml.push_str(&xml_escape(value));
    xml.push_str("</");
    xml.push_str(name);
    xml.push_str(">\n");
}

fn archive_basename(path: &Path, label: &str) -> Result<String, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("Could not inspect {label} '{}': {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "{label} '{}' must be a regular, non-symlink file.",
            path.display()
        ));
    }
    let basename = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty() && *name != "." && *name != "..")
        .ok_or_else(|| format!("{label} must have a valid UTF-8 filename."))?
        .to_owned();
    validate_xml_text(&basename, "Archive filename")?;
    Ok(basename)
}

fn validate_package_input(input: &PackageInput) -> Result<PackagePlan, String> {
    let firmware_name = required_text(&input.firmware_name, "Firmware name")?;
    let firmware_version = required_text(&input.firmware_version, "Firmware version")?;
    let platform_name = required_text(&input.platform_name, "Platform name")?;
    let platform_version = required_text(&input.platform_version, "Platform version")?;
    let developers: Vec<String> = input
        .developers
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    if developers.is_empty() {
        return Err("At least one developer name is required.".to_owned());
    }
    for developer in &developers {
        validate_xml_text(developer, "Developer name")?;
    }
    if input.devices.is_empty() {
        return Err("At least one supported device is required.".to_owned());
    }
    for device in &input.devices {
        required_text(&device.manufacturer, "Device manufacturer")?;
        required_text(&device.name, "Device name")?;
        required_text(&device.product_code, "Device product code")?;
    }
    if input.files.is_empty() {
        return Err("At least one partition ID and file mapping is required.".to_owned());
    }

    let pit_path = PathBuf::from(input.pit_path.trim());
    if pit_path.as_os_str().is_empty() {
        return Err("PIT file path is required.".to_owned());
    }
    let pit_name = archive_basename(&pit_path, "PIT file")?;
    if pit_name == "firmware.xml" {
        return Err("The PIT file cannot be named firmware.xml (reserved filename).".to_owned());
    }
    let mut names = std::collections::HashSet::new();
    names.insert("firmware.xml".to_owned());
    names.insert(pit_name.clone());

    let pit = PackageFile {
        partition_id: None,
        path: pit_path,
        archive_name: pit_name,
    };
    let mut ids = std::collections::HashSet::new();
    let mut files = Vec::with_capacity(input.files.len());
    for mapping in &input.files {
        let id_text = mapping.partition_id.trim();
        if id_text.is_empty() || !id_text.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(format!(
                "Partition ID '{}' must be a non-negative integer.",
                mapping.partition_id
            ));
        }
        let partition_id = id_text.parse::<u32>().map_err(|_| {
            format!("Partition ID '{id_text}' is outside the supported integer range.")
        })?;
        if !ids.insert(partition_id) {
            return Err(format!(
                "Partition ID {partition_id} is used more than once."
            ));
        }
        let path = PathBuf::from(mapping.path.trim());
        if path.as_os_str().is_empty() {
            return Err(format!("A file is required for partition {partition_id}."));
        }
        let archive_name = archive_basename(&path, "Partition file")?;
        if !names.insert(archive_name.clone()) {
            return Err(format!(
                "Archive filename '{archive_name}' is duplicated or reserved."
            ));
        }
        files.push(PackageFile {
            partition_id: Some(partition_id),
            path,
            archive_name,
        });
    }

    let homepage = input.homepage.trim();
    let donation_url = input.donation_url.trim();
    validate_xml_text(homepage, "Homepage URL")?;
    validate_xml_text(donation_url, "Donation URL")?;
    let mut firmware_xml =
        String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<firmware version=\"1\">\n");
    append_xml_element(&mut firmware_xml, "name", &firmware_name);
    append_xml_element(&mut firmware_xml, "version", &firmware_version);
    firmware_xml.push_str("  <platform>\n");
    append_xml_element(&mut firmware_xml, "name", &platform_name);
    append_xml_element(&mut firmware_xml, "version", &platform_version);
    firmware_xml.push_str("  </platform>\n  <developers>\n");
    for developer in &developers {
        append_xml_element(&mut firmware_xml, "name", developer);
    }
    firmware_xml.push_str("  </developers>\n");
    if !homepage.is_empty() {
        append_xml_element(&mut firmware_xml, "url", homepage);
    }
    if !donation_url.is_empty() {
        append_xml_element(&mut firmware_xml, "donateurl", donation_url);
    }
    firmware_xml.push_str("  <devices>\n");
    for device in &input.devices {
        firmware_xml.push_str("    <device>\n");
        append_xml_element(
            &mut firmware_xml,
            "manufacturer",
            device.manufacturer.trim(),
        );
        append_xml_element(&mut firmware_xml, "product", device.product_code.trim());
        append_xml_element(&mut firmware_xml, "name", device.name.trim());
        firmware_xml.push_str("    </device>\n");
    }
    firmware_xml.push_str("  </devices>\n");
    append_xml_element(&mut firmware_xml, "pit", &pit.archive_name);
    append_xml_element(
        &mut firmware_xml,
        "repartition",
        if input.repartition { "1" } else { "0" },
    );
    append_xml_element(
        &mut firmware_xml,
        "noreboot",
        if input.no_reboot { "1" } else { "0" },
    );
    firmware_xml.push_str("  <files>\n");
    for file in &files {
        firmware_xml.push_str("    <file>\n");
        append_xml_element(
            &mut firmware_xml,
            "id",
            &file
                .partition_id
                .expect("partition files have IDs")
                .to_string(),
        );
        append_xml_element(&mut firmware_xml, "filename", &file.archive_name);
        firmware_xml.push_str("    </file>\n");
    }
    firmware_xml.push_str("  </files>\n</firmware>\n");

    let output_path = PathBuf::from(input.output_path.trim());
    if output_path.as_os_str().is_empty() || output_path.file_name().is_none() {
        return Err("Output package path is required.".to_owned());
    }
    Ok(PackagePlan {
        output_path,
        firmware_xml,
        pit,
        files,
    })
}

fn open_regular_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "source is not a regular file",
        ));
    }
    Ok(file)
}

fn append_package_file<W: io::Write>(
    archive: &mut tar::Builder<W>,
    file: &PackageFile,
) -> io::Result<()> {
    let source = open_regular_file(&file.path)?;
    let size = source.metadata()?.len();
    let mut header = tar::Header::new_ustar();
    header.set_size(size);
    header.set_mode(0o644);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_cksum();
    archive.append_data(&mut header, &file.archive_name, source)
}

fn build_firmware_package(plan: PackagePlan) -> Result<PathBuf, String> {
    let output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&plan.output_path)
        .map_err(|error| {
            format!(
                "Could not create package '{}' without overwriting: {error}",
                plan.output_path.display()
            )
        })?;

    let output_path = plan.output_path.clone();
    let build_result = (|| -> io::Result<()> {
        let encoder = GzEncoder::new(output, Compression::default());
        let mut archive = tar::Builder::new(encoder);
        let mut header = tar::Header::new_ustar();
        header.set_size(plan.firmware_xml.len() as u64);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        archive.append_data(&mut header, "firmware.xml", plan.firmware_xml.as_bytes())?;
        append_package_file(&mut archive, &plan.pit)?;
        for file in &plan.files {
            append_package_file(&mut archive, file)?;
        }

        let encoder = archive.into_inner()?;
        let output = encoder.finish()?;
        output.sync_all()
    })();

    if let Err(error) = build_result {
        return match fs::remove_file(&output_path) {
            Ok(()) => Err(format!("Failed while building the firmware package: {error}")),
            Err(cleanup_error) => Err(format!(
                "Failed while building the firmware package: {error}; also could not remove partial output '{}': {cleanup_error}",
                output_path.display()
            )),
        };
    }
    Ok(output_path)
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
                if sender
                    .send(ProcessEvent::Output(format!("{line}\n")))
                    .is_err()
                {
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
        self.receive_package_events();
        if self.busy || self.package.busy || self.metadata_receiver.is_some() {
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
                    if self.busy || self.package.busy {
                        ui.spinner();
                    }
                });
            });
        });

        if self.active_tab == AppTab::Cli {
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
        }

        let mut start_package_build = false;
        let mut utility_command = None;
        let package_tab_enabled =
            !self.package.pit_path.trim().is_empty() && !self.package.files.is_empty();
        egui::CentralPanel::default().show(context, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(self.active_tab == AppTab::Cli, "Flash")
                    .clicked()
                {
                    self.active_tab = AppTab::Cli;
                }
                let create_package = ui.add_enabled(
                    package_tab_enabled || self.active_tab == AppTab::CreatePackage,
                    egui::SelectableLabel::new(
                        self.active_tab == AppTab::CreatePackage,
                        "Create Package",
                    ),
                );
                if create_package.clicked() {
                    self.active_tab = AppTab::CreatePackage;
                }
                if ui
                    .selectable_label(self.active_tab == AppTab::Utilities, "Utilities")
                    .clicked()
                {
                    self.active_tab = AppTab::Utilities;
                }
            });
            ui.separator();

            if self.active_tab == AppTab::Cli {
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
                render_flash_configuration(ui, &mut self.package);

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
            } else {
                if self.active_tab == AppTab::CreatePackage {
                    start_package_build = render_package_form(ui, &mut self.package);
                } else {
                    utility_command = render_utilities_tab(
                        ui,
                        self.busy,
                        &mut self.utility_pit_destination,
                        &mut self.utility_pit_file,
                        &mut self.output,
                    );
                }
            }
        });
        if start_package_build {
            self.start_package_build();
        }
        if let Some(arguments) = utility_command {
            self.run(arguments);
        }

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

fn render_utilities_tab(
    ui: &mut egui::Ui,
    busy: bool,
    pit_destination: &mut String,
    pit_file: &mut String,
    output: &mut String,
) -> Option<Vec<String>> {
    let mut command = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.columns(3, |columns| {
            columns[0].group(|ui| {
                ui.heading("Detect Device");
                if ui.add_enabled(!busy, egui::Button::new("Detect")).clicked() {
                    command = Some(vec!["detect".to_owned()]);
                }
            });
            columns[1].group(|ui| {
                ui.heading("Close PC Screen");
                if ui.add_enabled(!busy, egui::Button::new("Close")).clicked() {
                    command = Some(vec!["close-pc-screen".to_owned()]);
                }
            });
            columns[2].group(|ui| {
                ui.heading("Download PIT");
                ui.label("Destination File");
                ui.text_edit_singleline(pit_destination);
                if ui
                    .add_enabled(
                        !busy && !pit_destination.trim().is_empty(),
                        egui::Button::new("Download"),
                    )
                    .clicked()
                {
                    command = Some(vec![
                        "download-pit".to_owned(),
                        "--output".to_owned(),
                        pit_destination.trim().to_owned(),
                    ]);
                }
            });
        });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.group(|ui| {
                ui.heading("Print PIT");
                ui.label("PIT File");
                ui.text_edit_singleline(pit_file);
                if ui
                    .add_enabled(
                        !busy && !pit_file.trim().is_empty(),
                        egui::Button::new("Print"),
                    )
                    .clicked()
                {
                    command = Some(vec![
                        "print-pit".to_owned(),
                        "--file".to_owned(),
                        pit_file.trim().to_owned(),
                    ]);
                }
            });
            ui.group(|ui| {
                ui.heading("Output");
                if ui.add_enabled(!busy, egui::Button::new("Clear")).clicked() {
                    output.clear();
                }
            });
        });

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(output)
                        .desired_width(f32::INFINITY)
                        .interactive(false)
                        .font(egui::TextStyle::Monospace),
                );
            });
    });
    command
}

fn render_flash_configuration(ui: &mut egui::Ui, package: &mut PackageForm) {
    ui.group(|ui| {
        ui.heading("Options");
        ui.columns(2, |columns| {
            columns[0].group(|ui| {
                ui.heading("PIT");
                ui.text_edit_singleline(&mut package.pit_path);
                ui.checkbox(&mut package.repartition, "Repartition");
            });
            columns[1].group(|ui| {
                ui.heading("Partition Details");
                egui::Grid::new("partition-input-grid")
                    .num_columns(2)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        ui.label("Partition ID");
                        ui.text_edit_singleline(&mut package.new_partition_id);
                        ui.end_row();
                        ui.label("File");
                        ui.text_edit_singleline(&mut package.new_file_path);
                        ui.end_row();
                    });
                if ui.button("Add").clicked() {
                    package.files.push(PartitionFileInput {
                        partition_id: std::mem::take(&mut package.new_partition_id),
                        path: std::mem::take(&mut package.new_file_path),
                    });
                }
                let mut remove_file = None;
                egui::ScrollArea::vertical()
                    .max_height(90.0)
                    .show(ui, |ui| {
                        for (index, file) in package.files.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(format!("{} — {}", file.partition_id, file.path));
                                if ui.small_button("Remove").clicked() {
                                    remove_file = Some(index);
                                }
                            });
                        }
                    });
                if let Some(index) = remove_file {
                    package.files.remove(index);
                }
            });
        });
        ui.group(|ui| {
            ui.heading("Session");
            ui.checkbox(&mut package.no_reboot, "No Reboot");
            ui.label("No Reboot is included in firmware package metadata.");
        });
    });
}

fn render_package_form(ui: &mut egui::Ui, package: &mut PackageForm) -> bool {
    let mut build_requested = false;
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.columns(4, |columns| {
            for (column, (title, value)) in columns.iter_mut().zip([
                ("Firmware Name", &mut package.firmware_name),
                ("Firmware Version", &mut package.firmware_version),
                ("Platform Name", &mut package.platform_name),
                ("Platform Version", &mut package.platform_version),
            ]) {
                column.group(|ui| {
                    ui.heading(title);
                    ui.text_edit_singleline(value);
                });
            }
        });

        ui.add_space(6.0);
        let mut remove_developer = None;
        ui.group(|ui| {
            ui.heading("Developers");
            ui.columns(2, |columns| {
                egui::ScrollArea::vertical()
                    .max_height(82.0)
                    .show(&mut columns[0], |ui| {
                        for (index, developer) in package.developers.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(developer);
                                if ui.small_button("Remove").clicked() {
                                    remove_developer = Some(index);
                                }
                            });
                        }
                    });
                columns[1].group(|ui| {
                    ui.heading("Developer Info");
                    ui.horizontal(|ui| {
                        ui.label("Name");
                        ui.text_edit_singleline(&mut package.new_developer);
                        if ui.button("Add").clicked() {
                            let name = package.new_developer.trim();
                            if !name.is_empty() {
                                package.developers.push(name.to_owned());
                                package.new_developer.clear();
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Homepage");
                        ui.text_edit_singleline(&mut package.homepage);
                    });
                    ui.horizontal(|ui| {
                        ui.label("Donate");
                        ui.text_edit_singleline(&mut package.donation_url);
                    });
                });
            });
        });

        if let Some(index) = remove_developer {
            package.developers.remove(index);
        }

        ui.add_space(6.0);
        ui.columns(2, |columns| {
            let mut remove_device = None;
            columns[0].group(|ui| {
                ui.heading("Supported Devices");
                egui::ScrollArea::vertical()
                    .max_height(100.0)
                    .show(ui, |ui| {
                        for (index, device) in package.devices.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(format!(
                                    "{} — {} ({})",
                                    device.manufacturer, device.name, device.product_code
                                ));
                                if ui.small_button("Remove Device").clicked() {
                                    remove_device = Some(index);
                                }
                            });
                        }
                    });
            });
            columns[1].group(|ui| {
                ui.heading("Device Info");
                egui::Grid::new("device-input-grid")
                    .num_columns(2)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        ui.label("Name");
                        ui.text_edit_singleline(&mut package.device_name);
                        ui.end_row();
                        ui.label("Manufacturer");
                        ui.text_edit_singleline(&mut package.device_manufacturer);
                        ui.end_row();
                        ui.label("Product Code");
                        ui.text_edit_singleline(&mut package.device_product_code);
                        ui.end_row();
                    });
                if ui.button("Add Device").clicked() {
                    package.devices.push(SupportedDevice {
                        manufacturer: std::mem::take(&mut package.device_manufacturer),
                        name: std::mem::take(&mut package.device_name),
                        product_code: std::mem::take(&mut package.device_product_code),
                    });
                }
            });
            if let Some(index) = remove_device {
                package.devices.remove(index);
            }
        });

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Output .tar.gz");
            ui.text_edit_singleline(&mut package.output_path);
            if ui
                .add_enabled(!package.busy, egui::Button::new("Build"))
                .clicked()
            {
                build_requested = true;
            }
        });
        ui.label(&package.status);
        ui.colored_label(
            egui::Color32::GRAY,
            "The PIT, partition files, Repartition, and No Reboot settings come from the Flash tab. Existing output files are never overwritten.",
        );
    });
    build_requested
}

#[cfg(test)]
mod tests {
    use super::{
        build_firmware_package, compose_arguments, parse_arguments, parse_command_help,
        requires_flash_confirmation, validate_package_input, PackageInput, PartitionFileInput,
        SupportedDevice,
    };
    use flate2::read::GzDecoder;
    use std::{
        fs,
        io::Read,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn package_test_dir() -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock should be after UNIX epoch")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "heimdall-package-test-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir(&directory).expect("temporary test directory should be created");
        directory
    }

    fn valid_package_input(directory: &std::path::Path) -> PackageInput {
        let pit = directory.join("layout.pit");
        let image = directory.join("system.img");
        fs::write(&pit, b"pit-data").expect("PIT fixture should be written");
        fs::write(&image, b"image-data").expect("image fixture should be written");
        PackageInput {
            firmware_name: "Firmware & <test>".to_owned(),
            firmware_version: "1.0".to_owned(),
            platform_name: "Android".to_owned(),
            platform_version: "14".to_owned(),
            developers: "Example Developer".to_owned(),
            homepage: String::new(),
            donation_url: String::new(),
            devices: vec![SupportedDevice {
                manufacturer: "Example".to_owned(),
                name: "Device".to_owned(),
                product_code: "EX-1".to_owned(),
            }],
            pit_path: pit.to_string_lossy().into_owned(),
            repartition: false,
            no_reboot: false,
            files: vec![PartitionFileInput {
                partition_id: "42".to_owned(),
                path: image.to_string_lossy().into_owned(),
            }],
            output_path: directory
                .join("firmware.tar.gz")
                .to_string_lossy()
                .into_owned(),
        }
    }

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

    #[test]
    fn creates_flat_gzip_tar_with_escaped_manifest_and_sources() {
        let directory = package_test_dir();
        let plan = validate_package_input(&valid_package_input(&directory))
            .expect("valid package should pass validation");
        let output = build_firmware_package(plan).expect("firmware archive should be created");
        let archive_file = fs::File::open(output).expect("archive should exist");
        let mut archive = tar::Archive::new(GzDecoder::new(archive_file));
        let mut entries = archive
            .entries()
            .expect("tar entries should be readable")
            .map(|entry| {
                let mut entry = entry.expect("tar entry should be valid");
                let name = entry
                    .path()
                    .expect("archive path should be valid")
                    .to_string_lossy()
                    .into_owned();
                let mut contents = Vec::new();
                entry
                    .read_to_end(&mut contents)
                    .expect("archive content should be readable");
                (name, contents)
            })
            .collect::<Vec<_>>();
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        assert_eq!(
            entries
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            vec!["firmware.xml", "layout.pit", "system.img"]
        );
        let manifest = String::from_utf8(
            entries
                .iter()
                .find(|(name, _)| name == "firmware.xml")
                .expect("manifest should be included")
                .1
                .clone(),
        )
        .expect("manifest should be UTF-8");
        assert!(manifest.contains("Firmware &amp; &lt;test&gt;"));
        assert!(manifest.contains("<id>42</id>"));
        assert_eq!(
            entries
                .iter()
                .find(|(name, _)| name == "layout.pit")
                .unwrap()
                .1
                .as_slice(),
            b"pit-data"
        );
        assert_eq!(
            entries
                .iter()
                .find(|(name, _)| name == "system.img")
                .unwrap()
                .1
                .as_slice(),
            b"image-data"
        );
        fs::remove_dir_all(directory).expect("test files should be cleaned up");
    }

    #[test]
    fn rejects_invalid_ids_duplicate_basenames_and_existing_output() {
        let directory = package_test_dir();
        let mut input = valid_package_input(&directory);
        input.files[0].partition_id = "-1".to_owned();
        assert!(validate_package_input(&input)
            .err()
            .expect("negative ID should fail")
            .contains("non-negative integer"));

        input = valid_package_input(&directory);
        let duplicate = directory.join("system.img");
        input.files.push(PartitionFileInput {
            partition_id: "43".to_owned(),
            path: duplicate.to_string_lossy().into_owned(),
        });
        assert!(validate_package_input(&input)
            .err()
            .expect("duplicate archive basename should fail")
            .contains("duplicated or reserved"));

        input = valid_package_input(&directory);
        fs::write(&input.output_path, b"keep me").expect("existing output fixture");
        let plan = validate_package_input(&input).expect("valid input should validate");
        assert!(build_firmware_package(plan)
            .unwrap_err()
            .contains("without overwriting"));
        assert_eq!(
            fs::read(&input.output_path).expect("existing file should remain"),
            b"keep me"
        );
        fs::remove_dir_all(directory).expect("test files should be cleaned up");
    }

    #[test]
    fn validates_required_metadata_and_unique_partition_ids() {
        let directory = package_test_dir();
        let mut input = valid_package_input(&directory);
        input.firmware_name.clear();
        assert!(validate_package_input(&input)
            .err()
            .expect("missing firmware name should fail")
            .contains("Firmware name is required"));

        input = valid_package_input(&directory);
        input.files.push(PartitionFileInput {
            partition_id: "42".to_owned(),
            path: directory.join("system.img").to_string_lossy().into_owned(),
        });
        assert!(validate_package_input(&input)
            .err()
            .expect("duplicate partition ID should fail")
            .contains("used more than once"));
        fs::remove_dir_all(directory).expect("test files should be cleaned up");
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_sources() {
        use std::os::unix::fs::symlink;

        let directory = package_test_dir();
        let mut input = valid_package_input(&directory);
        let real_pit = directory.join("layout.pit");
        let linked_pit = directory.join("linked.pit");
        symlink(real_pit, &linked_pit).expect("symlink fixture should be created");
        input.pit_path = linked_pit.to_string_lossy().into_owned();
        assert!(validate_package_input(&input)
            .err()
            .expect("symlink PIT should fail")
            .contains("non-symlink"));
        fs::remove_dir_all(directory).expect("test files should be cleaned up");
    }
}
