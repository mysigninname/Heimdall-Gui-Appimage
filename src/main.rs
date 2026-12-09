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

struct PackageLoadEvent(Result<LoadedFirmwarePackage, String>);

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

#[derive(Clone, Debug, PartialEq, Eq)]
struct PitPartition {
    id: u32,
    name: String,
    flash_filename: String,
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

#[derive(Clone)]
struct PackagePartition {
    id: u32,
    filename: String,
}

struct FirmwarePackageManifest {
    name: String,
    version: String,
    platform_name: String,
    platform_version: String,
    developers: Vec<String>,
    homepage: String,
    devices: Vec<SupportedDevice>,
    pit_filename: String,
    repartition: bool,
    no_reboot: bool,
    files: Vec<PackagePartition>,
}

struct LoadedFirmwarePackage {
    path: PathBuf,
    directory: tempfile::TempDir,
    manifest: FirmwarePackageManifest,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum AppTab {
    LoadPackage,
    Cli,
    CreatePackage,
    Utilities,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Appearance {
    Light,
    Dark,
}

#[derive(Clone, Copy)]
enum LoadPackageAction {
    Browse,
    Customise,
    OpenDeveloperHomepage,
}

#[derive(Clone, Copy)]
enum FlashFormAction {
    BrowsePit,
    BrowsePartitionFile,
    AddPartition,
    RemovePartition,
    StartFlash,
}

#[derive(Clone, Copy)]
enum UtilitiesAction {
    DetectDevice,
    ClosePcScreen,
    ChoosePitDestination,
    DownloadPit,
    BrowsePrintPit,
    PrintPit,
}

enum UtilityCommand {
    DetectDevice,
    ClosePcScreen,
    DownloadPit(PathBuf),
    PrintPitDevice,
    PrintPitFile(PathBuf),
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
    pit_partitions: Vec<PitPartition>,
    selected_file_index: Option<usize>,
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
            pit_partitions: Vec::new(),
            selected_file_index: None,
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
    appearance: Appearance,
    resume_connection: bool,
    verbose_output: bool,
    about_open: bool,
    busy: bool,
    receiver: Option<Receiver<ProcessEvent>>,
    process_command: Option<String>,
    metadata_receiver: Option<Receiver<MetadataEvent>>,
    commands: Vec<CommandHelp>,
    cli_version: Option<String>,
    metadata_error: Option<String>,
    pending_flash: Option<Vec<String>>,
    flash_confirmation: String,
    package: PackageForm,
    active_flash_directory: Option<tempfile::TempDir>,
    utility_pit_destination: String,
    utility_pit_file: String,
    print_pit_from_device: bool,
    device_detected: bool,
    package_path: String,
    loaded_package: Option<LoadedFirmwarePackage>,
    package_load_receiver: Option<Receiver<PackageLoadEvent>>,
    package_load_status: String,
    package_load_busy: bool,
    package_repartition_recommended: bool,
    package_no_reboot_recommended: bool,
    running_flash: bool,
    flash_progress: u8,
    flash_output_tail: String,
}

impl Default for HeimdallApp {
    fn default() -> Self {
        Self {
            active_tab: AppTab::LoadPackage,
            action: "detect".to_owned(),
            action_search: String::new(),
            arguments: String::new(),
            output: "Choose an action or run a Heimdall command. Output will appear here."
                .to_owned(),
            status: "Ready".to_owned(),
            appearance: Appearance::Light,
            resume_connection: false,
            verbose_output: false,
            about_open: false,
            busy: false,
            receiver: None,
            process_command: None,
            metadata_receiver: None,
            commands: Vec::new(),
            cli_version: None,
            metadata_error: None,
            pending_flash: None,
            flash_confirmation: String::new(),
            package: PackageForm::default(),
            active_flash_directory: None,
            utility_pit_destination: String::new(),
            utility_pit_file: String::new(),
            print_pit_from_device: true,
            device_detected: false,
            package_path: String::new(),
            loaded_package: None,
            package_load_receiver: None,
            package_load_status: "Browse for a Heimdall firmware package (.gz).".to_owned(),
            package_load_busy: false,
            package_repartition_recommended: false,
            package_no_reboot_recommended: false,
            running_flash: false,
            flash_progress: 0,
            flash_output_tail: String::new(),
        }
    }
}

impl HeimdallApp {
    fn run(&mut self, mut arguments: Vec<String>) {
        if self.busy || arguments.is_empty() {
            return;
        }

        apply_flash_preferences(&mut arguments, self.resume_connection, self.verbose_output);

        if requires_flash_confirmation(&arguments) {
            self.pending_flash = Some(arguments);
            self.flash_confirmation.clear();
            return;
        }

        self.start_process(arguments);
    }

    fn start_process(&mut self, arguments: Vec<String>) {
        self.running_flash = arguments.first().map(String::as_str) == Some("flash");
        self.process_command = arguments.first().cloned();
        if self.running_flash {
            self.flash_progress = 0;
            self.flash_output_tail.clear();
        }
        if matches!(
            self.process_command.as_deref(),
            Some("detect" | "download-pit")
        ) {
            self.device_detected = false;
        }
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
                ProcessEvent::Output(line) => {
                    if self.running_flash {
                        self.flash_output_tail.push_str(&line);
                        if self.flash_output_tail.len() > 1024 {
                            let keep_from = self.flash_output_tail.len() - 512;
                            let boundary = self
                                .flash_output_tail
                                .char_indices()
                                .find(|(index, _)| *index >= keep_from)
                                .map(|(index, _)| index)
                                .unwrap_or(self.flash_output_tail.len());
                            self.flash_output_tail.drain(..boundary);
                        }
                        if let Some(progress) = parse_flash_progress(&self.flash_output_tail) {
                            self.flash_progress = progress;
                        }
                        if let Some(upload) = flash_upload_status(&self.flash_output_tail) {
                            self.status = upload;
                        }
                    }
                    self.output
                        .push_str(&line.replace('\r', "\n").replace('\u{8}', ""));
                }
                ProcessEvent::Finished { success, code } => {
                    self.busy = false;
                    if self.process_command.as_deref() == Some("detect") {
                        self.device_detected = success;
                    }
                    if success {
                        match self.process_command.as_deref() {
                            Some("detect" | "close-pc-screen") => {
                                self.resume_connection = false;
                            }
                            Some("download-pit" | "print-pit") => {
                                self.resume_connection = true;
                            }
                            _ => {}
                        }
                    }
                    if self.running_flash && success {
                        self.flash_progress = 100;
                        self.resume_connection = self.package.no_reboot;
                    }
                    self.running_flash = false;
                    self.process_command = None;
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

    fn begin_package_load(&mut self, path: PathBuf) {
        self.package_path = path.display().to_string();
        self.loaded_package = None;
        self.package_repartition_recommended = false;
        self.package_no_reboot_recommended = false;
        self.package_load_busy = true;
        self.package_load_status = "Reading firmware package…".to_owned();

        let (sender, receiver) = mpsc::channel();
        self.package_load_receiver = Some(receiver);
        thread::spawn(move || {
            let result = read_firmware_package(&path);
            let _ = sender.send(PackageLoadEvent(result));
        });
    }

    fn receive_package_load(&mut self) {
        let result = match self.package_load_receiver.as_ref() {
            Some(receiver) => match receiver.try_recv() {
                Ok(PackageLoadEvent(result)) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(
                    "Package loading stopped before reporting a result.".to_owned(),
                )),
            },
            None => None,
        };
        if let Some(result) = result {
            self.package_load_busy = false;
            self.package_load_receiver = None;
            match result {
                Ok(package) => {
                    self.package_load_status =
                        "Package loaded. Select Load / Customise to edit it on the Flash tab."
                            .to_owned();
                    self.package_path = package.path.display().to_string();
                    self.package_repartition_recommended = package.manifest.repartition;
                    self.package_no_reboot_recommended = package.manifest.no_reboot;
                    self.loaded_package = Some(package);
                }
                Err(error) => {
                    self.package_load_status = error;
                }
            }
        }
    }

    fn load_package_for_customising(&mut self) -> Result<(), String> {
        let package = self
            .loaded_package
            .as_ref()
            .ok_or_else(|| "Browse for a valid Heimdall firmware package first.".to_owned())?;
        let manifest = &package.manifest;
        let package_directory = package.directory.path();
        let flash_directory = tempfile::Builder::new()
            .prefix("heimdall-flash-")
            .tempdir()
            .map_err(|error| format!("Could not create working firmware directory: {error}"))?;

        let pit_source = package_directory.join(&manifest.pit_filename);
        let pit_partitions = parse_pit_file(&pit_source)?;
        for file in &manifest.files {
            if !pit_partitions
                .iter()
                .any(|partition| partition.id == file.id)
            {
                return Err(format!(
                    "Firmware package partition ID {} is not flashable in its PIT.",
                    file.id
                ));
            }
        }
        let pit_path = flash_directory.path().join(&manifest.pit_filename);
        fs::copy(&pit_source, &pit_path)
            .map_err(|error| format!("Could not stage PIT file for flashing: {error}"))?;
        let mut files = Vec::with_capacity(manifest.files.len());
        for file in &manifest.files {
            let source = package_directory.join(&file.filename);
            let staged_path = flash_directory.path().join(&file.filename);
            fs::copy(&source, &staged_path).map_err(|error| {
                format!(
                    "Could not stage partition file '{}' for flashing: {error}",
                    file.filename
                )
            })?;
            files.push(PartitionFileInput {
                partition_id: file.id.to_string(),
                path: staged_path.display().to_string(),
            });
        }

        self.package.pit_path = pit_path.display().to_string();
        self.package.files = files;
        self.package.pit_partitions = pit_partitions;
        self.package.selected_file_index = (!self.package.files.is_empty()).then_some(0);
        self.package.repartition = self.package_repartition_recommended;
        self.package.no_reboot = self.package_no_reboot_recommended;
        self.active_flash_directory = Some(flash_directory);
        self.active_tab = AppTab::Cli;
        self.action = "flash".to_owned();
        let mut arguments = vec!["--pit".to_owned(), self.package.pit_path.clone()];
        if self.package.repartition {
            arguments.push("--repartition".to_owned());
        }
        if self.package.no_reboot {
            arguments.push("--no-reboot".to_owned());
        }
        for (file, mapped) in manifest.files.iter().zip(&self.package.files) {
            arguments.push(format!("--{}", file.id));
            arguments.push(mapped.path.clone());
        }
        self.arguments = arguments.join("\n");
        self.status =
            "Package loaded for customisation; review options before flashing.".to_owned();
        Ok(())
    }

    fn select_flash_pit(&mut self, path: PathBuf) {
        match parse_pit_file(&path) {
            Ok(partitions) => {
                let previous_partitions =
                    std::mem::replace(&mut self.package.pit_partitions, partitions.clone());
                let mut unmatched_mappings = 0;
                for file in &mut self.package.files {
                    let Ok(id) = file.partition_id.parse::<u32>() else {
                        unmatched_mappings += 1;
                        continue;
                    };
                    let old_name = previous_partitions
                        .iter()
                        .find(|partition| partition.id == id)
                        .map(|partition| partition.name.as_str());
                    let replacement = old_name
                        .and_then(|name| partitions.iter().find(|partition| partition.name == name))
                        .or_else(|| partitions.iter().find(|partition| partition.id == id));
                    if let Some(partition) = replacement {
                        file.partition_id = partition.id.to_string();
                    } else {
                        unmatched_mappings += 1;
                    }
                }
                self.package.pit_path = path.display().to_string();
                self.status = if unmatched_mappings == 0 {
                    format!(
                        "Loaded PIT with {} flashable partitions.",
                        self.package.pit_partitions.len()
                    )
                } else {
                    format!(
                        "Loaded PIT with {} flashable partitions; {unmatched_mappings} existing mappings need review.",
                        self.package.pit_partitions.len()
                    )
                };
            }
            Err(error) => {
                self.status = error;
            }
        }
    }

    fn add_flash_partition(&mut self) {
        let used_ids: std::collections::HashSet<u32> = self
            .package
            .files
            .iter()
            .filter_map(|file| file.partition_id.parse().ok())
            .collect();
        let Some(partition) = self
            .package
            .pit_partitions
            .iter()
            .find(|partition| !used_ids.contains(&partition.id))
        else {
            return;
        };
        self.package.files.push(PartitionFileInput {
            partition_id: partition.id.to_string(),
            path: String::new(),
        });
        self.package.selected_file_index = Some(self.package.files.len() - 1);
    }

    fn remove_selected_flash_partition(&mut self) {
        if let Some(index) = self
            .package
            .selected_file_index
            .filter(|index| *index < self.package.files.len())
        {
            self.package.files.remove(index);
            self.package.selected_file_index = if self.package.files.is_empty() {
                None
            } else {
                Some(index.min(self.package.files.len() - 1))
            };
        }
    }

    fn select_partition_file(&mut self, path: PathBuf) {
        if let Some(index) = self
            .package
            .selected_file_index
            .filter(|index| *index < self.package.files.len())
        {
            self.package.files[index].path = path.display().to_string();
            let id = self.package.files[index].partition_id.parse::<u32>().ok();
            let expected_partition = id.and_then(|id| {
                self.package
                    .pit_partitions
                    .iter()
                    .find(|partition| partition.id == id)
            });
            let expected_extension = expected_partition
                .and_then(|partition| Path::new(&partition.flash_filename).extension())
                .and_then(|extension| extension.to_str());
            let selected_extension = path.extension().and_then(|extension| extension.to_str());
            self.status = match (expected_extension, selected_extension) {
                (Some(expected), Some(selected)) if !expected.eq_ignore_ascii_case(selected) => {
                    format!(
                        "Selected file for partition {}; PIT expects a .{expected} file.",
                        expected_partition
                            .map(|partition| partition.name.as_str())
                            .unwrap_or("unknown")
                    )
                }
                _ => format!("Selected file for partition {}.", id.unwrap_or_default()),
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

fn flash_settings_valid(package: &PackageForm) -> bool {
    if package.pit_path.trim().is_empty()
        || !Path::new(package.pit_path.trim()).is_file()
        || package.files.is_empty()
    {
        return false;
    }
    let mut ids = std::collections::HashSet::new();
    package.files.iter().all(|file| {
        let Ok(id) = file.partition_id.parse::<u32>() else {
            return false;
        };
        ids.insert(id)
            && package
                .pit_partitions
                .iter()
                .any(|partition| partition.id == id)
            && Path::new(file.path.trim()).is_file()
    })
}

fn build_flash_arguments(package: &PackageForm) -> Result<Vec<String>, String> {
    if !flash_settings_valid(package) {
        return Err(
            "Select a valid PIT and add at least one partition file before flashing.".into(),
        );
    }
    if parse_pit_file(Path::new(package.pit_path.trim()))? != package.pit_partitions {
        return Err("The PIT file changed after it was loaded; browse for it again.".to_owned());
    }
    let mut arguments = vec!["flash".to_owned()];
    if package.repartition {
        arguments.push("--repartition".to_owned());
    }
    arguments.push("--pit".to_owned());
    arguments.push(package.pit_path.trim().to_owned());
    for file in &package.files {
        arguments.push(format!("--{}", file.partition_id));
        arguments.push(file.path.trim().to_owned());
    }
    if package.no_reboot {
        arguments.push("--no-reboot".to_owned());
    }
    Ok(arguments)
}

fn parse_flash_progress(output: &str) -> Option<u8> {
    output
        .match_indices('%')
        .filter_map(|(percent_index, _)| {
            let before_percent = &output[..percent_index];
            let digits_start = before_percent
                .char_indices()
                .rev()
                .take_while(|(_, character)| character.is_ascii_digit())
                .last()
                .map(|(index, _)| index)?;
            let digits = &before_percent[digits_start..];
            let progress = digits.parse::<u8>().ok()?;
            (progress <= 100).then_some(progress)
        })
        .next_back()
}

fn flash_upload_status(output: &str) -> Option<String> {
    let upload = output.rsplit("Uploading ").next()?;
    if upload.len() == output.len() {
        return None;
    }
    let name = upload
        .split(['\n', '\r', '\u{8}'])
        .next()
        .unwrap_or_default()
        .trim();
    (!name.is_empty()).then(|| format!("Uploading {name}"))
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

fn add_pit_extension(mut path: PathBuf) -> PathBuf {
    let has_pit_extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pit"));
    if !has_pit_extension {
        let mut filename = path.file_name().unwrap_or_default().to_os_string();
        filename.push(".pit");
        path.set_file_name(filename);
    }
    path
}

fn parse_pit_file(path: &Path) -> Result<Vec<PitPartition>, String> {
    let data = fs::read(path)
        .map_err(|error| format!("Could not read PIT file '{}': {error}", path.display()))?;
    parse_pit_bytes(&data)
}

fn parse_pit_bytes(data: &[u8]) -> Result<Vec<PitPartition>, String> {
    const HEADER_SIZE: usize = 28;
    const ENTRY_SIZE: usize = 132;
    const FILE_IDENTIFIER: u32 = 0x1234_9876;

    let read_u32 = |offset: usize| -> Option<u32> {
        let bytes: [u8; 4] = data.get(offset..offset + 4)?.try_into().ok()?;
        Some(u32::from_le_bytes(bytes))
    };
    if read_u32(0) != Some(FILE_IDENTIFIER) {
        return Err("The selected file is not a valid Heimdall PIT file.".to_owned());
    }

    let entry_count = read_u32(4)
        .ok_or_else(|| "The PIT file is truncated before its entry count.".to_owned())?
        as usize;
    let required_size = HEADER_SIZE
        .checked_add(
            entry_count
                .checked_mul(ENTRY_SIZE)
                .ok_or_else(|| "The PIT entry count is too large.".to_owned())?,
        )
        .ok_or_else(|| "The PIT file size is invalid.".to_owned())?;
    if entry_count == 0 || data.len() < required_size {
        return Err("The PIT file is truncated or contains no entries.".to_owned());
    }

    let read_field = |offset: usize, length: usize| -> Result<String, String> {
        let bytes = data
            .get(offset..offset + length)
            .ok_or_else(|| "The PIT file is truncated within a partition entry.".to_owned())?;
        let end = bytes
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(bytes.len());
        Ok(String::from_utf8_lossy(&bytes[..end]).trim().to_owned())
    };
    let mut partitions = Vec::new();
    for index in 0..entry_count {
        let offset = HEADER_SIZE + index * ENTRY_SIZE;
        let id = read_u32(offset + 8)
            .ok_or_else(|| "The PIT file is truncated within a partition entry.".to_owned())?;
        let name = read_field(offset + 36, 32)?;
        if name.is_empty() || name == "PIT" || name == "PT" {
            continue;
        }
        partitions.push(PitPartition {
            id,
            name,
            flash_filename: read_field(offset + 68, 32)?,
        });
    }
    if partitions.is_empty() {
        return Err("The PIT contains no flashable partitions.".to_owned());
    }
    Ok(partitions)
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
    let pit_partitions = parse_pit_file(&pit.path)?;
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
        if !pit_partitions
            .iter()
            .any(|partition| partition.id == partition_id)
        {
            return Err(format!(
                "Partition ID {partition_id} is not flashable in the selected PIT."
            ));
        }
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

fn parse_firmware_manifest(xml: &str) -> Result<FirmwarePackageManifest, String> {
    let mut reader = quick_xml::Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut elements = Vec::<String>::new();
    let mut text = String::new();
    let mut values = std::collections::HashMap::<String, Vec<String>>::new();
    let mut found_root = false;

    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(event)) => {
                let name = std::str::from_utf8(event.name().as_ref())
                    .map_err(|error| format!("Invalid XML element name: {error}"))?
                    .to_owned();
                if elements.is_empty() {
                    if found_root || name != "firmware" {
                        return Err(
                            "Firmware XML must have one <firmware> root element.".to_owned()
                        );
                    }
                    let mut format_version = None;
                    for attribute in event.attributes() {
                        let attribute = attribute
                            .map_err(|error| format!("Invalid firmware.xml attribute: {error}"))?;
                        if attribute.key.as_ref() == b"version" {
                            format_version = Some(
                                reader
                                    .decoder()
                                    .decode(attribute.value.as_ref())
                                    .map_err(|error| {
                                        format!("Invalid firmware.xml format version: {error}")
                                    })?
                                    .into_owned(),
                            );
                        }
                    }
                    let format_version = format_version
                        .ok_or_else(|| "Firmware XML is missing its format version.".to_owned())?
                        .parse::<u32>()
                        .map_err(|_| "Firmware XML has a malformed format version.".to_owned())?;
                    if format_version > 1 {
                        return Err(format!(
                            "Firmware package format version {format_version} is newer than supported version 1."
                        ));
                    }
                    found_root = true;
                }
                elements.push(name);
            }
            Ok(quick_xml::events::Event::Text(event)) => {
                let decoded = event
                    .xml10_content()
                    .map_err(|error| format!("Could not decode firmware.xml text: {error}"))?;
                let value = quick_xml::escape::unescape(&decoded)
                    .map_err(|error| format!("Invalid entity in firmware.xml: {error}"))?;
                text.push_str(&value);
            }
            Ok(quick_xml::events::Event::CData(event)) => {
                let decoded = event
                    .decode()
                    .map_err(|error| format!("Could not decode firmware.xml CDATA: {error}"))?;
                text.push_str(&decoded);
            }
            Ok(quick_xml::events::Event::GeneralRef(event)) => {
                let reference = event
                    .decode()
                    .map_err(|error| format!("Could not decode firmware.xml entity: {error}"))?;
                let reference = format!("&{reference};");
                let value = quick_xml::escape::unescape(&reference)
                    .map_err(|error| format!("Invalid entity in firmware.xml: {error}"))?;
                text.push_str(&value);
            }
            Ok(quick_xml::events::Event::End(_)) => {
                if !elements.is_empty() {
                    let value = text.trim().to_owned();
                    if !value.is_empty() {
                        values.entry(elements.join("/")).or_default().push(value);
                    }
                    text.clear();
                    elements.pop();
                }
            }
            Ok(quick_xml::events::Event::Empty(_)) => {}
            Ok(quick_xml::events::Event::Eof) => break,
            Ok(_) => {}
            Err(error) => return Err(format!("Invalid firmware.xml: {error}")),
        }
    }
    if !found_root || !elements.is_empty() {
        return Err("Firmware XML is incomplete.".to_owned());
    }

    let first = |path: &str, label: &str| -> Result<String, String> {
        values
            .get(path)
            .and_then(|values| values.first())
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("Firmware package is missing {label}."))
    };
    let bool_value = |path: &str, label: &str| -> Result<bool, String> {
        match first(path, label)?.as_str() {
            "1" | "true" => Ok(true),
            "0" | "false" => Ok(false),
            value => Err(format!(
                "Firmware package has an invalid {label} value: {value}"
            )),
        }
    };

    let name = first("firmware/name", "firmware name")?;
    let version = first("firmware/version", "firmware version")?;
    let platform_name = first("firmware/platform/name", "platform name")?;
    let platform_version = first("firmware/platform/version", "platform version")?;
    let pit_filename = first("firmware/pit", "PIT filename")?;
    validate_archive_filename(&pit_filename, "PIT filename")?;

    let developers = values
        .get("firmware/developers/name")
        .cloned()
        .unwrap_or_default();
    if developers.is_empty() {
        return Err("Firmware package is missing developer information.".to_owned());
    }
    let homepage = values
        .get("firmware/url")
        .and_then(|values| values.first())
        .map(|value| value.trim().to_owned())
        .unwrap_or_default();

    let mut devices = Vec::new();
    if let Some(device_names) = values.get("firmware/devices/device/name") {
        for (index, device_name) in device_names.iter().enumerate() {
            let indexed_value = |path: &str, label: &str| -> Result<String, String> {
                values
                    .get(path)
                    .and_then(|values| values.get(index))
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| format!("Firmware package is missing device {label}."))
            };
            devices.push(SupportedDevice {
                manufacturer: indexed_value(
                    "firmware/devices/device/manufacturer",
                    "manufacturer",
                )?,
                product_code: indexed_value("firmware/devices/device/product", "product code")?,
                name: device_name.trim().to_owned(),
            });
        }
    }
    if devices.is_empty() {
        return Err("Firmware package is missing supported devices.".to_owned());
    }

    let ids = values
        .get("firmware/files/file/id")
        .cloned()
        .unwrap_or_default();
    let filenames = values
        .get("firmware/files/file/filename")
        .cloned()
        .unwrap_or_default();
    if ids.is_empty() || ids.len() != filenames.len() {
        return Err("Firmware package has an incomplete partition/file mapping.".to_owned());
    }
    let mut files = Vec::with_capacity(ids.len());
    let mut seen_ids = std::collections::HashSet::new();
    let mut seen_filenames = std::collections::HashSet::new();
    for (id, filename) in ids.iter().zip(filenames) {
        let id = id
            .trim()
            .parse::<u32>()
            .map_err(|_| format!("Firmware package has invalid partition ID: {id}"))?;
        let filename = filename.trim().to_owned();
        validate_archive_filename(&filename, "partition filename")?;
        if !seen_ids.insert(id) || !seen_filenames.insert(filename.clone()) {
            return Err("Firmware package has duplicate partition IDs or filenames.".to_owned());
        }
        files.push(PackagePartition { id, filename });
    }
    if seen_filenames.contains(&pit_filename) || seen_filenames.contains("firmware.xml") {
        return Err("Firmware package contains duplicate or reserved filenames.".to_owned());
    }

    Ok(FirmwarePackageManifest {
        name,
        version,
        platform_name,
        platform_version,
        developers,
        homepage,
        devices,
        pit_filename,
        repartition: bool_value("firmware/repartition", "repartition")?,
        no_reboot: bool_value("firmware/noreboot", "no-reboot")?,
        files,
    })
}

fn validate_archive_filename(filename: &str, label: &str) -> Result<(), String> {
    let path = Path::new(filename);
    let mut components = path.components();
    if filename.is_empty()
        || !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || components.next().is_some()
        || filename == "firmware.xml"
    {
        return Err(format!(
            "Firmware package has an unsafe {label}: {filename}"
        ));
    }
    Ok(())
}

fn validated_developer_homepage(value: &str) -> Result<url::Url, String> {
    let url = url::Url::parse(value.trim())
        .map_err(|error| format!("Cannot open invalid developer homepage URL: {error}"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("Developer homepage must be a valid HTTP or HTTPS URL.".to_owned());
    }
    Ok(url)
}

fn open_developer_homepage(value: &str) -> Result<(), String> {
    let url = validated_developer_homepage(value)?;
    webbrowser::open(url.as_str())
        .map_err(|error| format!("Could not open developer homepage: {error}"))
}

fn read_firmware_package(path: &Path) -> Result<LoadedFirmwarePackage, String> {
    if !path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gz"))
    {
        return Err("Select a Heimdall firmware package with a .gz extension.".to_owned());
    }

    let input = File::open(path).map_err(|error| {
        format!(
            "Could not open firmware package '{}': {error}",
            path.display()
        )
    })?;
    let directory = tempfile::Builder::new()
        .prefix("heimdall-package-")
        .tempdir()
        .map_err(|error| format!("Could not create temporary package directory: {error}"))?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(input));
    let mut seen_names = std::collections::HashSet::new();
    for entry in archive
        .entries()
        .map_err(|error| format!("Could not read package TAR archive: {error}"))?
    {
        let mut entry = entry.map_err(|error| format!("Invalid package TAR entry: {error}"))?;
        if !entry.header().entry_type().is_file() {
            return Err("Firmware packages may contain only regular files.".to_owned());
        }
        let entry_path = entry
            .path()
            .map_err(|error| format!("Invalid package filename: {error}"))?
            .into_owned();
        let filename = entry_path
            .file_name()
            .and_then(|filename| filename.to_str())
            .ok_or_else(|| "Firmware package contains a non-UTF-8 filename.".to_owned())?
            .to_owned();
        if filename != "firmware.xml" {
            validate_archive_filename(&filename, "archive filename")?;
        }
        if entry_path.components().count() != 1 {
            return Err(
                "Firmware package entries must be flat (no directories or paths).".to_owned(),
            );
        }
        if !seen_names.insert(filename.clone()) {
            return Err(format!(
                "Firmware package contains duplicate file: {filename}"
            ));
        }
        let size = entry
            .header()
            .size()
            .map_err(|error| format!("Invalid size for package file '{filename}': {error}"))?;
        if size > 8 * 1024 * 1024 * 1024 {
            return Err(format!(
                "Package file '{filename}' exceeds the 8 GiB size limit."
            ));
        }
        if filename == "firmware.xml" && size > 1024 * 1024 {
            return Err("firmware.xml exceeds the 1 MiB size limit.".to_owned());
        }

        let output_path = directory.path().join(&filename);
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&output_path)
            .map_err(|error| format!("Could not extract package file '{filename}': {error}"))?;
        io::copy(&mut entry, &mut output)
            .map_err(|error| format!("Could not extract package file '{filename}': {error}"))?;
    }

    if !seen_names.contains("firmware.xml") {
        return Err("Firmware package does not contain firmware.xml.".to_owned());
    }
    let xml_path = directory.path().join("firmware.xml");
    let xml = fs::read_to_string(&xml_path)
        .map_err(|error| format!("Could not read firmware.xml: {error}"))?;
    let manifest = parse_firmware_manifest(&xml)?;
    for required_file in std::iter::once(manifest.pit_filename.as_str())
        .chain(manifest.files.iter().map(|file| file.filename.as_str()))
    {
        if !seen_names.contains(required_file) {
            return Err(format!(
                "Firmware package is missing referenced file '{required_file}'."
            ));
        }
    }

    Ok(LoadedFirmwarePackage {
        path: path.to_owned(),
        directory,
        manifest,
    })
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

fn apply_flash_preferences(arguments: &mut Vec<String>, resume: bool, verbose: bool) {
    if arguments.first().map(String::as_str) != Some("flash") {
        return;
    }

    for (enabled, option) in [(resume, "--resume"), (verbose, "--verbose")] {
        if enabled && !arguments.iter().any(|argument| argument == option) {
            arguments.push(option.to_owned());
        }
    }
}

fn build_utility_arguments(command: UtilityCommand, resume: bool, verbose: bool) -> Vec<String> {
    let mut arguments = match command {
        UtilityCommand::DetectDevice => {
            let mut arguments = vec!["detect".to_owned()];
            if verbose {
                arguments.push("--verbose".to_owned());
            }
            arguments
        }
        UtilityCommand::ClosePcScreen => {
            let mut arguments = vec!["close-pc-screen".to_owned()];
            append_utility_preferences(&mut arguments, resume, verbose);
            arguments
        }
        UtilityCommand::DownloadPit(path) => {
            let mut arguments = vec![
                "download-pit".to_owned(),
                "--output".to_owned(),
                path.display().to_string(),
                "--no-reboot".to_owned(),
            ];
            append_utility_preferences(&mut arguments, resume, verbose);
            arguments
        }
        UtilityCommand::PrintPitDevice => {
            let mut arguments = vec![
                "print-pit".to_owned(),
                "--stdout-errors".to_owned(),
                "--no-reboot".to_owned(),
            ];
            append_utility_preferences(&mut arguments, resume, verbose);
            return arguments;
        }
        UtilityCommand::PrintPitFile(path) => {
            let mut arguments = vec![
                "print-pit".to_owned(),
                "--file".to_owned(),
                path.display().to_string(),
                "--stdout-errors".to_owned(),
                "--no-reboot".to_owned(),
            ];
            append_utility_preferences(&mut arguments, resume, verbose);
            return arguments;
        }
    };
    arguments.push("--stdout-errors".to_owned());
    arguments
}

fn append_utility_preferences(arguments: &mut Vec<String>, resume: bool, verbose: bool) {
    if resume {
        arguments.push("--resume".to_owned());
    }
    if verbose {
        arguments.push("--verbose".to_owned());
    }
}

fn requires_flash_confirmation(arguments: &[String]) -> bool {
    arguments.first().is_some_and(|command| command == "flash")
}

fn forward_output<R: BufRead>(reader: R, sender: Sender<ProcessEvent>) {
    let mut reader = reader;
    let mut buffer = [0; 2048];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return,
            Ok(count) => {
                let output = String::from_utf8_lossy(&buffer[..count]).into_owned();
                if sender.send(ProcessEvent::Output(output)).is_err() {
                    return;
                }
            }
            Err(error) => {
                let _ = sender.send(ProcessEvent::Output(format!(
                    "\nCould not read Heimdall output: {error}\n"
                )));
                return;
            }
        }
    }
}

fn main() -> eframe::Result<()> {
    let icon_image = image::load_from_memory(include_bytes!("../assets/heimdall-frontend.png"))
        .expect("bundled Heimdall icon must be a valid PNG")
        .into_rgba8();
    let (icon_width, icon_height) = icon_image.dimensions();
    let icon = egui::IconData {
        rgba: icon_image.into_raw(),
        width: icon_width,
        height: icon_height,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 820.0])
            .with_min_inner_size([960.0, 680.0])
            .with_app_id("heimdall-gui")
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        &format!("Heimdall {}", app_version()),
        options,
        Box::new(|creation_context| {
            creation_context
                .egui_ctx
                .set_visuals(egui::Visuals::light());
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
        self.receive_package_load();
        if self.busy
            || self.package.busy
            || self.package_load_busy
            || self.metadata_receiver.is_some()
        {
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
                    if self.busy || self.package.busy || self.package_load_busy {
                        ui.spinner();
                    }
                });
            });
        });

        let mut open_donation_page = false;
        let mut appearance_changed = false;
        egui::TopBottomPanel::top("main-menu").show(context, |ui| {
            ui.horizontal(|ui| {
                ui.menu_button("Options", |ui| {
                    ui.menu_button("Appearance", |ui| {
                        if ui
                            .radio_value(&mut self.appearance, Appearance::Light, "Light")
                            .clicked()
                        {
                            appearance_changed = true;
                        }
                        if ui
                            .radio_value(&mut self.appearance, Appearance::Dark, "Dark")
                            .clicked()
                        {
                            appearance_changed = true;
                        }
                    });
                });
                ui.menu_button("Donate", |ui| {
                    if ui.button("Donate To Glass Echidna").clicked() {
                        open_donation_page = true;
                        ui.close_menu();
                    }
                });
                ui.menu_button("Advanced", |ui| {
                    ui.checkbox(&mut self.resume_connection, "Resume Connection")
                        .on_hover_text("Pass --resume to Heimdall flash commands.");
                    ui.checkbox(&mut self.verbose_output, "Verbose Output")
                        .on_hover_text("Pass --verbose to Heimdall flash commands.");
                });
                ui.menu_button("Help", |ui| {
                    if ui.button("About Heimdall").clicked() {
                        self.about_open = true;
                        ui.close_menu();
                    }
                });
            });
        });
        if appearance_changed {
            context.set_visuals(match self.appearance {
                Appearance::Light => egui::Visuals::light(),
                Appearance::Dark => egui::Visuals::dark(),
            });
        }
        if open_donation_page {
            self.status = match webbrowser::open("http://www.glassechidna.com.au/donate/") {
                Ok(()) => "Opened Glass Echidna's donation page.".to_owned(),
                Err(error) => format!("Could not open donation page: {error}"),
            };
        }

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
        let mut utilities_action = None;
        let mut load_package_action = None;
        let mut flash_form_action = None;
        let package_tab_enabled =
            !self.package.pit_path.trim().is_empty() && !self.package.files.is_empty();
        egui::CentralPanel::default().show(context, |ui| {
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(self.active_tab == AppTab::LoadPackage, "Load Package")
                    .clicked()
                {
                    self.active_tab = AppTab::LoadPackage;
                }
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

            if self.active_tab == AppTab::LoadPackage {
                load_package_action = render_load_package_tab(ui, self);
            } else if self.active_tab == AppTab::Cli {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    flash_form_action = render_flash_configuration(
                        ui,
                        &mut self.package,
                        &mut self.resume_connection,
                        self.busy,
                        &self.status,
                        &self.output,
                        self.flash_progress,
                    );

                    ui.add_space(8.0);
                    ui.colored_label(
                        egui::Color32::from_rgb(235, 180, 90),
                        "Flashing can permanently damage your device. Verify the device, every argument, and every firmware file before proceeding.",
                    );

                    ui.collapsing("Advanced CLI command and output", |ui| {
                        ui.horizontal(|ui| {
                            let detect = ui.add_enabled(
                                !self.busy,
                                egui::Button::new("Detect device")
                                    .selected(self.action == "detect"),
                            );
                            let version = ui.add_enabled(
                                !self.busy,
                                egui::Button::new("Show CLI version")
                                    .selected(self.action == "version"),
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
                            .max_height(220.0)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(&mut self.output)
                                        .desired_width(f32::INFINITY)
                                        .interactive(false)
                                        .font(egui::TextStyle::Monospace),
                                );
                            });
                    });
                });
            } else {
                if self.active_tab == AppTab::CreatePackage {
                    start_package_build = render_package_form(ui, &mut self.package);
                } else {
                    utilities_action = render_utilities_tab(
                        ui,
                        self.busy,
                        &self.utility_pit_destination,
                        &self.utility_pit_file,
                        &mut self.print_pit_from_device,
                        self.device_detected,
                        &mut self.output,
                    );
                }
            }
        });
        if self.about_open {
            egui::Window::new("About Heimdall")
                .open(&mut self.about_open)
                .resizable(false)
                .show(context, |ui| {
                    ui.heading(format!("Heimdall GUI v{}", app_version()));
                    ui.label(format!(
                        "Bundled Heimdall CLI: {}",
                        self.cli_version.as_deref().unwrap_or("version unavailable")
                    ));
                    ui.separator();
                    ui.label("Load Package: review firmware metadata, then use Load / Customise to prepare the Flash tab. This never flashes automatically.");
                    ui.label("Flash: review every option and file. A flash command requires typing FLASH before it runs.");
                    ui.label("Create Package: build a Heimdall firmware archive from a PIT and partition files.");
                    ui.label("Utilities: detect a device or print/download a PIT file.");
                    ui.separator();
                    ui.hyperlink_to(
                        "Heimdall upstream project",
                        "https://github.com/Benjamin-Dobell/Heimdall",
                    );
                });
        }
        if start_package_build {
            self.start_package_build();
        }
        match utilities_action {
            Some(UtilitiesAction::DetectDevice) => self.run(build_utility_arguments(
                UtilityCommand::DetectDevice,
                self.resume_connection,
                self.verbose_output,
            )),
            Some(UtilitiesAction::ClosePcScreen) => self.run(build_utility_arguments(
                UtilityCommand::ClosePcScreen,
                self.resume_connection,
                self.verbose_output,
            )),
            Some(UtilitiesAction::ChoosePitDestination) => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("PIT files", &["pit"])
                    .set_file_name("device.pit")
                    .save_file()
                {
                    self.utility_pit_destination = add_pit_extension(path).display().to_string();
                }
            }
            Some(UtilitiesAction::DownloadPit) => self.run(build_utility_arguments(
                UtilityCommand::DownloadPit(PathBuf::from(self.utility_pit_destination.trim())),
                self.resume_connection,
                self.verbose_output,
            )),
            Some(UtilitiesAction::BrowsePrintPit) => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("PIT files", &["pit"])
                    .pick_file()
                {
                    self.utility_pit_file = path.display().to_string();
                }
            }
            Some(UtilitiesAction::PrintPit) => {
                let command = if self.print_pit_from_device {
                    UtilityCommand::PrintPitDevice
                } else {
                    UtilityCommand::PrintPitFile(PathBuf::from(self.utility_pit_file.trim()))
                };
                self.run(build_utility_arguments(
                    command,
                    self.resume_connection,
                    self.verbose_output,
                ));
            }
            None => {}
        }
        match flash_form_action {
            Some(FlashFormAction::BrowsePit) => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("PIT files", &["pit"])
                    .pick_file()
                {
                    self.select_flash_pit(path);
                }
            }
            Some(FlashFormAction::BrowsePartitionFile) => {
                if let Some(path) = rfd::FileDialog::new().pick_file() {
                    self.select_partition_file(path);
                }
            }
            Some(FlashFormAction::AddPartition) => self.add_flash_partition(),
            Some(FlashFormAction::RemovePartition) => self.remove_selected_flash_partition(),
            Some(FlashFormAction::StartFlash) => match build_flash_arguments(&self.package) {
                Ok(arguments) => self.run(arguments),
                Err(error) => self.status = error,
            },
            None => {}
        }
        match load_package_action {
            Some(LoadPackageAction::Browse) => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Heimdall Firmware Package", &["gz"])
                    .pick_file()
                {
                    self.begin_package_load(path);
                }
            }
            Some(LoadPackageAction::Customise) => {
                if let Err(error) = self.load_package_for_customising() {
                    self.package_load_status = error;
                }
            }
            Some(LoadPackageAction::OpenDeveloperHomepage) => {
                let result = self
                    .loaded_package
                    .as_ref()
                    .ok_or_else(|| "No firmware package is loaded.".to_owned())
                    .and_then(|package| open_developer_homepage(&package.manifest.homepage));
                self.package_load_status = match result {
                    Ok(()) => "Opened the developer homepage in your browser.".to_owned(),
                    Err(error) => error,
                };
            }
            None => {}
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
    pit_destination: &str,
    pit_file: &str,
    print_pit_from_device: &mut bool,
    device_detected: bool,
    output: &mut String,
) -> Option<UtilitiesAction> {
    let mut action = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.columns(2, |columns| {
            columns[0].group(|ui| {
                ui.heading("Detect Device");
                ui.horizontal(|ui| {
                    ui.add_enabled(
                        false,
                        egui::RadioButton::new(device_detected, "Device Detected"),
                    );
                    if ui.add_enabled(!busy, egui::Button::new("Detect")).clicked() {
                        action = Some(UtilitiesAction::DetectDevice);
                    }
                    ui.button("?").on_hover_text(
                        "Detect whether or not a device is connected in download mode.",
                    );
                });
            });
            columns[0].add_space(8.0);
            columns[0].group(|ui| {
                ui.heading("Download PIT");
                ui.label("Destination File");
                ui.horizontal(|ui| {
                    let mut destination = pit_destination.to_owned();
                    ui.add(
                        egui::TextEdit::singleline(&mut destination)
                            .desired_width((ui.available_width() - 92.0).max(0.0))
                            .interactive(false),
                    );
                    if ui
                        .add_enabled(!busy, egui::Button::new("Save As..."))
                        .clicked()
                    {
                        action = Some(UtilitiesAction::ChoosePitDestination);
                    }
                });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !busy && !pit_destination.trim().is_empty(),
                            egui::Button::new("Download"),
                        )
                        .clicked()
                    {
                        action = Some(UtilitiesAction::DownloadPit);
                    }
                    ui.button("?")
                        .on_hover_text("Download and save a device's PIT file.");
                });
            });

            columns[1].group(|ui| {
                ui.heading("Close PC Screen");
                ui.horizontal(|ui| {
                    if ui.add_enabled(!busy, egui::Button::new("Close")).clicked() {
                        action = Some(UtilitiesAction::ClosePcScreen);
                    }
                    ui.button("?").on_hover_text(
                        "Close the \"device <--> PC\" screen displayed on a device.",
                    );
                });
            });
            columns[1].add_space(8.0);
            columns[1].group(|ui| {
                ui.heading("Print PIT");
                ui.horizontal(|ui| {
                    ui.radio_value(print_pit_from_device, true, "Device");
                    ui.radio_value(print_pit_from_device, false, "Local File");
                });
                ui.add_enabled_ui(!*print_pit_from_device && !busy, |ui| {
                    ui.label("PIT File");
                    ui.horizontal(|ui| {
                        let mut local_pit = pit_file.to_owned();
                        ui.add(
                            egui::TextEdit::singleline(&mut local_pit)
                                .desired_width((ui.available_width() - 70.0).max(0.0))
                                .interactive(false),
                        );
                        if ui.button("Browse").clicked() {
                            action = Some(UtilitiesAction::BrowsePrintPit);
                        }
                    });
                });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !busy && (*print_pit_from_device || !pit_file.trim().is_empty()),
                            egui::Button::new("Print"),
                        )
                        .clicked()
                    {
                        action = Some(UtilitiesAction::PrintPit);
                    }
                    ui.button("?").on_hover_text(
                        "Print the contents of a PIT file in a human readable fashion.",
                    );
                });
            });
        });

        ui.add_space(8.0);
        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.heading("Output");
                if ui.add_enabled(!busy, egui::Button::new("Clear")).clicked() {
                    output.clear();
                }
            });
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .max_height(280.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(output)
                            .desired_width(f32::INFINITY)
                            .interactive(false)
                            .font(egui::TextStyle::Monospace),
                    );
                });
        });
    });
    action
}

fn render_load_package_tab(ui: &mut egui::Ui, app: &mut HeimdallApp) -> Option<LoadPackageAction> {
    let mut action = None;
    let available_height = ui.available_height();
    let top_height = 58.0;
    let footer_height = 32.0;
    let section_gap = 8.0;
    let content_height =
        (available_height - top_height - footer_height - section_gap * 2.0).max(80.0);
    let width = ui.available_width();

    ui.allocate_ui_with_layout(
        egui::vec2(width, top_height),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.group(|ui| {
                ui.heading("Heimdall Firmware Package");
                ui.horizontal(|ui| {
                    let browse_width = ui.fonts(|fonts| {
                        fonts
                            .layout_no_wrap(
                                "Browse".to_owned(),
                                egui::TextStyle::Button.resolve(ui.style()),
                                ui.visuals().text_color(),
                            )
                            .size()
                            .x
                    }) + ui.spacing().button_padding.x * 2.0;
                    let path_width =
                        (ui.available_width() - browse_width - ui.spacing().item_spacing.x)
                            .max(0.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut app.package_path)
                            .desired_width(path_width)
                            .hint_text("Select a Heimdall firmware package (*.gz)"),
                    );
                    if ui
                        .add_enabled(
                            !app.package_load_busy && !app.busy,
                            egui::Button::new("Browse"),
                        )
                        .clicked()
                    {
                        action = Some(LoadPackageAction::Browse);
                    }
                });
            });
        },
    );

    ui.add_space(section_gap);
    ui.allocate_ui_with_layout(
        egui::vec2(width, content_height),
        egui::Layout::left_to_right(egui::Align::Min),
        |ui| {
            ui.columns(2, |columns| {
                columns[0].vertical(|ui| {
                    let package = app.loaded_package.as_ref();
                    ui.group(|ui| {
                        ui.heading("Firmware Name");
                        readonly_package_field(
                            ui,
                            package
                                .map(|loaded| loaded.manifest.name.as_str())
                                .unwrap_or(""),
                        );
                    });
                    ui.group(|ui| {
                        ui.heading("Version");
                        readonly_package_field(
                            ui,
                            package
                                .map(|loaded| loaded.manifest.version.as_str())
                                .unwrap_or(""),
                        );
                    });
                    ui.group(|ui| {
                        ui.heading("Platform");
                        let platform = package
                            .map(|loaded| {
                                format!(
                                    "{} ({})",
                                    loaded.manifest.platform_name, loaded.manifest.platform_version
                                )
                            })
                            .unwrap_or_default();
                        readonly_package_field(ui, &platform);
                    });
                    ui.group(|ui| {
                        ui.heading("Developer(s)");
                        let mut developers = package
                            .map(|loaded| loaded.manifest.developers.join(", "))
                            .unwrap_or_default();
                        ui.horizontal(|ui| {
                            let homepage = package.map(|loaded| loaded.manifest.homepage.as_str());
                            let homepage_is_valid = homepage
                                .and_then(|value| validated_developer_homepage(value).ok())
                                .is_some();
                            ui.add(
                                egui::TextEdit::singleline(&mut developers)
                                    .desired_width((ui.available_width() - 150.0).max(100.0))
                                    .interactive(false),
                            );
                            if ui
                                .add_enabled(
                                    homepage_is_valid,
                                    egui::Button::new("Developer Homepage"),
                                )
                                .on_disabled_hover_text(
                                    "This package does not contain a valid HTTP(S) homepage URL.",
                                )
                                .clicked()
                            {
                                action = Some(LoadPackageAction::OpenDeveloperHomepage);
                            }
                        });
                    });
                    let devices_height = (ui.available_height() - 42.0).max(80.0);
                    ui.group(|ui| {
                        ui.heading("Supported Devices");
                        let mut devices = package
                            .map(|package| {
                                package
                                    .manifest
                                    .devices
                                    .iter()
                                    .map(|device| {
                                        format!(
                                            "{} — {} ({})",
                                            device.manufacturer, device.name, device.product_code
                                        )
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                            .unwrap_or_default();
                        ui.add(
                            egui::TextEdit::multiline(&mut devices)
                                .desired_width(f32::INFINITY)
                                .min_size(egui::vec2(ui.available_width(), devices_height))
                                .hint_text("Supported devices will appear here after loading.")
                                .interactive(false),
                        );
                    });
                });

                columns[1].vertical(|ui| {
                    let package = app.loaded_package.as_ref();
                    let package_files_height = (ui.available_height() - 112.0).max(60.0);
                    ui.group(|ui| {
                        ui.heading("Package Files");
                        let mut contents = package
                            .map(|package| {
                                std::iter::once(format!("PIT: {}", package.manifest.pit_filename))
                                    .chain(
                                        package
                                            .manifest
                                            .files
                                            .iter()
                                            .map(|file| format!("{} — {}", file.id, file.filename)),
                                    )
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                            .unwrap_or_default();
                        ui.add(
                            egui::TextEdit::multiline(&mut contents)
                                .desired_width(f32::INFINITY)
                                .min_size(egui::vec2(ui.available_width(), package_files_height))
                                .hint_text("Package contents will appear here after loading.")
                                .interactive(false),
                        );
                    });
                    ui.add_enabled_ui(
                        !app.package_load_busy && !app.busy && app.loaded_package.is_some(),
                        |ui| {
                            ui.group(|ui| {
                                ui.checkbox(
                                    &mut app.package_repartition_recommended,
                                    "Repartition Recommended",
                                );
                                ui.checkbox(
                                    &mut app.package_no_reboot_recommended,
                                    "No Reboot Recommended",
                                );
                            });
                        },
                    );
                });
            });
        },
    );

    ui.add_space(section_gap);
    ui.allocate_ui_with_layout(
        egui::vec2(width, footer_height),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            if ui
                .add_enabled(
                    !app.package_load_busy && !app.busy && app.loaded_package.is_some(),
                    egui::Button::new("Load / Customise"),
                )
                .clicked()
            {
                action = Some(LoadPackageAction::Customise);
            }
            if app.package_load_busy {
                ui.spinner();
            }
            ui.label(&app.package_load_status);
        },
    );
    action
}

fn readonly_package_field(ui: &mut egui::Ui, value: &str) {
    let mut value = value.to_owned();
    ui.add(
        egui::TextEdit::singleline(&mut value)
            .desired_width(f32::INFINITY)
            .interactive(false),
    );
}

fn render_flash_configuration(
    ui: &mut egui::Ui,
    package: &mut PackageForm,
    resume_connection: &mut bool,
    busy: bool,
    status: &str,
    output: &str,
    flash_progress: u8,
) -> Option<FlashFormAction> {
    let mut action = None;
    let pit_loaded =
        !package.pit_partitions.is_empty() && Path::new(package.pit_path.trim()).is_file();
    let valid_settings = flash_settings_valid(package);
    let files_ready = package
        .files
        .iter()
        .all(|file| !file.path.trim().is_empty() && Path::new(file.path.trim()).is_file());
    let used_ids: std::collections::HashSet<u32> = package
        .files
        .iter()
        .filter_map(|file| file.partition_id.parse().ok())
        .collect();
    let can_add = pit_loaded
        && files_ready
        && package
            .pit_partitions
            .iter()
            .any(|partition| !used_ids.contains(&partition.id));
    let selected_index = package
        .selected_file_index
        .filter(|index| *index < package.files.len());
    let selected_id =
        selected_index.and_then(|index| package.files[index].partition_id.parse::<u32>().ok());
    let partition_choices: Vec<PitPartition> = package
        .pit_partitions
        .iter()
        .filter(|partition| !used_ids.contains(&partition.id) || Some(partition.id) == selected_id)
        .cloned()
        .collect();

    ui.columns(2, |columns| {
        columns[0].vertical(|ui| {
            ui.group(|ui| {
                ui.heading("Options");
                ui.group(|ui| {
                    ui.heading("PIT");
                    ui.horizontal(|ui| {
                        let mut pit_path = package.pit_path.clone();
                        ui.add(
                            egui::TextEdit::singleline(&mut pit_path)
                                .desired_width((ui.available_width() - 102.0).max(0.0))
                                .interactive(false),
                        );
                        if ui
                            .add_enabled(!busy, egui::Button::new("Browse"))
                            .clicked()
                        {
                            action = Some(FlashFormAction::BrowsePit);
                        }
                        ui.button("?").on_hover_text(
                            "You can retrieve/download your device's PIT file from the Utilities tab.",
                        );
                    });
                    ui.add_enabled_ui(pit_loaded && !busy, |ui| {
                        ui.checkbox(&mut package.repartition, "Repartition");
                    });
                    if !pit_loaded {
                        ui.label("Load a valid PIT file to enable Repartition and partition mapping.");
                    }
                });

                ui.group(|ui| {
                    ui.heading("Partition Details");
                    let mut selection = selected_id;
                    let selected_name = selected_id
                        .and_then(|id| {
                            package
                                .pit_partitions
                                .iter()
                                .find(|partition| partition.id == id)
                        })
                        .map(|partition| partition.name.as_str())
                        .unwrap_or("Select a partition");
                    ui.horizontal(|ui| {
                        ui.label("Partition Name");
                        ui.add_enabled_ui(
                            selected_index.is_some() && pit_loaded && !busy,
                            |ui| {
                                egui::ComboBox::from_id_salt("flash-partition-name")
                                    .selected_text(selected_name)
                                    .show_ui(ui, |ui| {
                                        for partition in &partition_choices {
                                            ui.selectable_value(
                                                &mut selection,
                                                Some(partition.id),
                                                &partition.name,
                                            );
                                        }
                                    });
                            });
                    });
                    if selection != selected_id {
                        if let (Some(index), Some(id)) = (selected_index, selection) {
                            package.files[index].partition_id = id.to_string();
                        }
                    }
                    ui.horizontal(|ui| {
                        ui.label("Partition ID");
                        let mut partition_id = selection.map(|id| id.to_string()).unwrap_or_default();
                        ui.add(
                            egui::TextEdit::singleline(&mut partition_id)
                                .desired_width(ui.available_width())
                                .interactive(false),
                        )
                        .on_hover_text("This ID is provided by the selected PIT partition.");
                    });
                    ui.horizontal(|ui| {
                        ui.label("File");
                        let mut file_path = selected_index
                            .and_then(|index| package.files.get(index))
                            .map(|file| file.path.clone())
                            .unwrap_or_default();
                        ui.add(
                            egui::TextEdit::singleline(&mut file_path)
                                .desired_width((ui.available_width() - 70.0).max(0.0))
                                .interactive(false),
                        );
                        if ui
                            .add_enabled(
                                selected_index.is_some() && pit_loaded && !busy,
                                egui::Button::new("Browse"),
                            )
                            .clicked()
                        {
                            action = Some(FlashFormAction::BrowsePartitionFile);
                        }
                    });
                });
            });

            ui.group(|ui| {
                ui.heading("Status");
                let mut display_output = output.to_owned();
                egui::ScrollArea::vertical()
                    .max_height(150.0)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut display_output)
                                .desired_width(f32::INFINITY)
                                .desired_rows(5)
                                .interactive(false)
                                .font(egui::TextStyle::Monospace),
                        );
                    });
                ui.horizontal(|ui| {
                    ui.label(status);
                    ui.add(
                        egui::ProgressBar::new(flash_progress as f32 / 100.0)
                            .text(format!("{flash_progress}%"))
                            .desired_width(ui.available_width()),
                    );
                });
            });
        });

        columns[1].vertical(|ui| {
            ui.group(|ui| {
                ui.heading("Partitions (Files)");
                let field_fill = ui.visuals().widgets.inactive.bg_fill;
                let field_stroke = ui.visuals().widgets.inactive.bg_stroke;
                egui::Frame::new()
                    .fill(field_fill)
                    .stroke(field_stroke)
                    .show(ui, |ui| {
                    let list_width = ui.available_width();
                    ui.allocate_ui_with_layout(
                        egui::vec2(list_width, 190.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.add_enabled_ui(pit_loaded && !busy, |ui| {
                                egui::ScrollArea::vertical()
                                    .auto_shrink([false, false])
                                    .max_height(190.0)
                                    .show(ui, |ui| {
                                        for (index, file) in package.files.iter().enumerate() {
                                            let partition_name = file
                                                .partition_id
                                                .parse::<u32>()
                                                .ok()
                                                .and_then(|id| {
                                                    package
                                                        .pit_partitions
                                                        .iter()
                                                        .find(|partition| partition.id == id)
                                                })
                                                .map(|partition| partition.name.as_str())
                                                .unwrap_or("Unknown partition");
                                            let filename = Path::new(&file.path)
                                                .file_name()
                                                .and_then(|name| name.to_str())
                                                .filter(|name| !name.is_empty())
                                                .unwrap_or("(select a file)");
                                            let selected =
                                                package.selected_file_index == Some(index);
                                            if ui
                                                .add_sized(
                                                    [
                                                        ui.available_width(),
                                                        ui.spacing().interact_size.y,
                                                    ],
                                                    egui::SelectableLabel::new(
                                                        selected,
                                                        format!("{partition_name} — {filename}"),
                                                    ),
                                                )
                                                .on_hover_text(
                                                    "Select this partition to view its details or remove it.",
                                                )
                                                .clicked()
                                            {
                                                package.selected_file_index = Some(index);
                                            }
                                        }
                                    });
                            });
                        },
                    );
                });
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(can_add && !busy, egui::Button::new("Add"))
                        .clicked()
                    {
                        action = Some(FlashFormAction::AddPartition);
                    }
                    ui.button("?").on_hover_text(
                        "Use Add to add additional files to be flashed. Select a partition and file before adding more.",
                    );
                    if ui
                        .add_enabled(selected_index.is_some() && !busy, egui::Button::new("Remove"))
                        .clicked()
                    {
                        action = Some(FlashFormAction::RemovePartition);
                    }
                });
            });

            ui.group(|ui| {
                ui.heading("Session");
                ui.add_enabled_ui(valid_settings && !busy, |ui| {
                    ui.checkbox(&mut package.no_reboot, "No Reboot");
                    ui.checkbox(resume_connection, "Resume Connection");
                });
                ui.label("Start remains unavailable until a partition and file are added.");
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(valid_settings && !busy, egui::Button::new("Start"))
                        .clicked()
                    {
                        action = Some(FlashFormAction::StartFlash);
                    }
                    ui.button("?").on_hover_text(
                        "The \"Start\" button will remain inactive until at least one partition/file is added.",
                    );
                });
            });
        });
    });
    action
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
        add_pit_extension, apply_flash_preferences, build_firmware_package, build_flash_arguments,
        build_utility_arguments, compose_arguments, flash_settings_valid, parse_arguments,
        parse_command_help, parse_firmware_manifest, parse_flash_progress, parse_pit_bytes,
        read_firmware_package, requires_flash_confirmation, validate_package_input, AppTab,
        Appearance, HeimdallApp, PackageForm, PackageInput, PartitionFileInput, SupportedDevice,
        UtilityCommand,
    };
    use flate2::read::GzDecoder;
    use std::{
        fs,
        io::Read,
        path::{Path, PathBuf},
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

    fn pit_fixture() -> Vec<u8> {
        let mut data = vec![0; 28 + 4 * 132];
        data[0..4].copy_from_slice(&0x1234_9876u32.to_le_bytes());
        data[4..8].copy_from_slice(&4u32.to_le_bytes());
        for (index, id, name, filename) in [
            (0usize, 42u32, "SYSTEM", "system.img"),
            (1, 2, "PIT", "partition.pit"),
            (2, 3, "PT", ""),
            (3, 43, "CACHE", "cache.img"),
        ] {
            let offset = 28 + index * 132;
            data[offset + 8..offset + 12].copy_from_slice(&id.to_le_bytes());
            data[offset + 36..offset + 36 + name.len()].copy_from_slice(name.as_bytes());
            data[offset + 68..offset + 68 + filename.len()].copy_from_slice(filename.as_bytes());
        }
        data
    }

    fn valid_package_input(directory: &std::path::Path) -> PackageInput {
        let pit = directory.join("layout.pit");
        let image = directory.join("system.img");
        fs::write(&pit, pit_fixture()).expect("PIT fixture should be written");
        fs::write(&image, b"image-data").expect("image fixture should be written");
        PackageInput {
            firmware_name: "Firmware & <test>".to_owned(),
            firmware_version: "1.0".to_owned(),
            platform_name: "Android".to_owned(),
            platform_version: "14".to_owned(),
            developers: "Example Developer".to_owned(),
            homepage: "https://example.com/developer".to_owned(),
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
    fn light_appearance_is_the_default() {
        assert_eq!(HeimdallApp::default().appearance, Appearance::Light);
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
    fn parses_flashable_pit_entries_and_rejects_truncated_data() {
        let partitions = parse_pit_bytes(&pit_fixture()).expect("PIT fixture should parse");
        assert_eq!(partitions.len(), 2);
        assert_eq!(partitions[0].id, 42);
        assert_eq!(partitions[0].name, "SYSTEM");
        assert_eq!(partitions[0].flash_filename, "system.img");
        assert!(parse_pit_bytes(&pit_fixture()[..40]).is_err());
    }

    #[test]
    fn accepts_duplicate_partition_ids_like_upstream() {
        let mut pit = pit_fixture();
        let second_id = 28 + 3 * 132 + 8;
        pit[second_id..second_id + 4].copy_from_slice(&42u32.to_le_bytes());

        let partitions = parse_pit_bytes(&pit).expect("upstream accepts duplicate PIT IDs");
        assert_eq!(partitions.len(), 2);
        assert_eq!(partitions[0].id, partitions[1].id);
    }

    #[test]
    fn flash_settings_require_a_valid_pit_and_complete_file_mappings() {
        let directory = package_test_dir();
        let mut package = PackageForm::default();
        let pit = directory.join("layout.pit");
        let image = directory.join("system.img");
        fs::write(&pit, pit_fixture()).expect("PIT fixture should be written");
        fs::write(&image, b"image-data").expect("image fixture should be written");
        package.pit_path = pit.display().to_string();
        package.pit_partitions = parse_pit_bytes(&pit_fixture()).expect("PIT fixture should parse");
        package.files.push(PartitionFileInput {
            partition_id: "42".to_owned(),
            path: image.display().to_string(),
        });
        assert!(flash_settings_valid(&package));
        package.files[0].path.clear();
        assert!(!flash_settings_valid(&package));
        package.files[0].path = image.display().to_string();
        package.repartition = true;
        package.no_reboot = true;
        assert_eq!(
            build_flash_arguments(&package).expect("complete flash settings should build"),
            vec![
                "flash",
                "--repartition",
                "--pit",
                pit.to_str().unwrap(),
                "--42",
                image.to_str().unwrap(),
                "--no-reboot"
            ]
        );
        fs::remove_dir_all(directory).expect("test files should be cleaned up");
    }

    #[test]
    fn changing_pit_remaps_existing_files_by_partition_name() {
        let directory = package_test_dir();
        let pit = directory.join("new-layout.pit");
        let image = directory.join("system.img");
        let mut pit_data = pit_fixture();
        pit_data[28 + 8..28 + 12].copy_from_slice(&99u32.to_le_bytes());
        fs::write(&pit, pit_data).expect("replacement PIT should be written");
        fs::write(&image, b"image-data").expect("image fixture should be written");

        let mut app = HeimdallApp::default();
        app.package.pit_partitions =
            parse_pit_bytes(&pit_fixture()).expect("original PIT fixture should parse");
        app.package.files.push(PartitionFileInput {
            partition_id: "42".to_owned(),
            path: image.display().to_string(),
        });
        app.package.selected_file_index = Some(0);

        app.select_flash_pit(pit.clone());

        assert_eq!(app.package.pit_path, pit.display().to_string());
        assert_eq!(app.package.files[0].partition_id, "99");
        assert!(app.status.contains("Loaded PIT"));
        fs::remove_dir_all(directory).expect("test files should be cleaned up");
    }

    #[test]
    fn extracts_flash_percentages_from_heimdall_output() {
        assert_eq!(parse_flash_progress("Uploading SYSTEM\n 42%\x08"), Some(42));
        assert_eq!(parse_flash_progress("4%\x0864%\x08"), Some(64));
        assert_eq!(parse_flash_progress("complete 100%"), Some(100));
        assert_eq!(parse_flash_progress("Uploading SYSTEM"), None);
        assert_eq!(parse_flash_progress("Loading 101%"), None);
    }

    #[test]
    fn builds_utility_commands_with_upstream_options() {
        assert_eq!(
            build_utility_arguments(UtilityCommand::DetectDevice, true, true),
            vec!["detect", "--verbose", "--stdout-errors"]
        );
        assert_eq!(
            build_utility_arguments(UtilityCommand::ClosePcScreen, true, true),
            vec![
                "close-pc-screen",
                "--resume",
                "--verbose",
                "--stdout-errors"
            ]
        );
        assert_eq!(
            build_utility_arguments(
                UtilityCommand::DownloadPit(PathBuf::from("/tmp/device.pit")),
                true,
                true
            ),
            vec![
                "download-pit",
                "--output",
                "/tmp/device.pit",
                "--no-reboot",
                "--resume",
                "--verbose",
                "--stdout-errors"
            ]
        );
        assert_eq!(
            build_utility_arguments(UtilityCommand::PrintPitDevice, false, false),
            vec!["print-pit", "--stdout-errors", "--no-reboot"]
        );
        assert_eq!(
            build_utility_arguments(
                UtilityCommand::PrintPitFile(PathBuf::from("/tmp/local pit.pit")),
                false,
                false
            ),
            vec![
                "print-pit",
                "--file",
                "/tmp/local pit.pit",
                "--stdout-errors",
                "--no-reboot"
            ]
        );
    }

    #[test]
    fn adds_pit_extension_to_download_destination() {
        assert_eq!(
            add_pit_extension(PathBuf::from("/tmp/device")).as_path(),
            Path::new("/tmp/device.pit")
        );
        assert_eq!(
            add_pit_extension(PathBuf::from("/tmp/device.PIT")).as_path(),
            Path::new("/tmp/device.PIT")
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
    fn advanced_preferences_apply_only_to_flash_and_avoid_duplicate_flags() {
        let mut flash = vec![
            "flash".to_owned(),
            "--pit".to_owned(),
            "layout.pit".to_owned(),
        ];
        apply_flash_preferences(&mut flash, true, true);
        assert_eq!(
            flash,
            vec!["flash", "--pit", "layout.pit", "--resume", "--verbose"]
        );

        apply_flash_preferences(&mut flash, true, true);
        assert_eq!(
            flash
                .iter()
                .filter(|argument| argument.as_str() == "--resume")
                .count(),
            1
        );
        assert_eq!(
            flash
                .iter()
                .filter(|argument| argument.as_str() == "--verbose")
                .count(),
            1
        );

        let mut detect = vec!["detect".to_owned()];
        apply_flash_preferences(&mut detect, true, true);
        assert_eq!(detect, vec!["detect"]);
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
    fn developer_homepage_only_accepts_http_and_https_urls() {
        assert_eq!(
            super::validated_developer_homepage(" https://example.com/path ")
                .expect("HTTPS homepage should be valid")
                .as_str(),
            "https://example.com/path"
        );
        assert_eq!(
            super::validated_developer_homepage("http://example.com")
                .expect("HTTP homepage should be valid")
                .scheme(),
            "http"
        );
        assert!(super::validated_developer_homepage("file:///etc/passwd").is_err());
        assert!(super::validated_developer_homepage("not a URL").is_err());
    }

    #[test]
    fn bundled_window_icon_is_a_decodable_png() {
        let icon = image::load_from_memory(include_bytes!("../assets/heimdall-frontend.png"))
            .expect("bundled Heimdall icon should decode");
        assert!(icon.width() > 0);
        assert!(icon.height() > 0);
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
            pit_fixture().as_slice()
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
    fn loads_package_metadata_and_extracts_files_for_flash_setup() {
        let directory = package_test_dir();
        let plan = validate_package_input(&valid_package_input(&directory))
            .expect("valid package should pass validation");
        let package_path =
            build_firmware_package(plan).expect("firmware archive should be created");
        let loaded =
            read_firmware_package(&package_path).expect("valid firmware archive should load");

        assert_eq!(loaded.manifest.name, "Firmware & <test>");
        assert_eq!(loaded.manifest.version, "1.0");
        assert_eq!(loaded.manifest.platform_name, "Android");
        assert_eq!(loaded.manifest.platform_version, "14");
        assert_eq!(loaded.manifest.developers, vec!["Example Developer"]);
        assert_eq!(loaded.manifest.homepage, "https://example.com/developer");
        assert_eq!(loaded.manifest.devices.len(), 1);
        assert_eq!(loaded.manifest.devices[0].product_code, "EX-1");
        assert_eq!(loaded.manifest.pit_filename, "layout.pit");
        assert_eq!(loaded.manifest.files[0].id, 42);
        assert_eq!(loaded.manifest.files[0].filename, "system.img");
        assert_eq!(
            fs::read(loaded.directory.path().join("layout.pit")).expect("PIT should be extracted"),
            pit_fixture()
        );
        assert_eq!(
            fs::read(loaded.directory.path().join("system.img"))
                .expect("mapped image should be extracted"),
            b"image-data"
        );
        drop(loaded);
        fs::remove_dir_all(directory).expect("test files should be cleaned up");
    }

    #[test]
    fn load_customise_prepares_cli_flash_arguments_without_running_them() {
        let directory = package_test_dir();
        let mut input = valid_package_input(&directory);
        input.repartition = true;
        input.no_reboot = true;
        let plan = validate_package_input(&input).expect("valid package should pass validation");
        let package_path =
            build_firmware_package(plan).expect("firmware archive should be created");
        let loaded =
            read_firmware_package(&package_path).expect("valid firmware archive should load");
        let mut app = HeimdallApp {
            package_repartition_recommended: loaded.manifest.repartition,
            package_no_reboot_recommended: loaded.manifest.no_reboot,
            loaded_package: Some(loaded),
            ..HeimdallApp::default()
        };

        app.load_package_for_customising()
            .expect("package should prepare flash settings");

        assert_eq!(app.active_tab, AppTab::Cli);
        assert_eq!(app.action, "flash");
        let arguments = super::compose_arguments(&app.action, &app.arguments);
        assert_eq!(arguments[0], "flash");
        assert!(arguments.contains(&"--pit".to_owned()));
        assert!(arguments.contains(&"--repartition".to_owned()));
        assert!(arguments.contains(&"--no-reboot".to_owned()));
        assert!(arguments.contains(&"--42".to_owned()));
        assert_eq!(app.package.files.len(), 1);
        assert!(PathBuf::from(&app.package.files[0].path).is_file());
        assert!(!app.busy);
        drop(app);
        fs::remove_dir_all(directory).expect("test files should be cleaned up");
    }

    #[test]
    fn rejects_package_manifest_with_unsafe_archive_paths() {
        let manifest = r#"<?xml version="1.0"?>
            <firmware version="1">
              <name>Test</name><version>1</version>
              <platform><name>Android</name><version>14</version></platform>
              <developers><name>Dev</name></developers>
              <devices><device><manufacturer>Example</manufacturer><product>EX</product><name>Device</name></device></devices>
              <pit>../layout.pit</pit><repartition>0</repartition><noreboot>0</noreboot>
              <files><file><id>42</id><filename>system.img</filename></file></files>
            </firmware>"#;
        assert!(parse_firmware_manifest(manifest)
            .err()
            .expect("traversal path must be rejected")
            .contains("unsafe PIT filename"));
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
