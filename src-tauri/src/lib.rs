use cursepack::{decode_theme, inspect};
use oxideav_ico::{read_ani, read_ico, select_largest};
use std::{collections::HashMap, fs, path::Path, path::PathBuf};
use tauri::Manager;
mod commands;

#[cfg(target_os = "windows")]
use window_vibrancy::apply_mica;

#[cfg(target_os = "windows")]
#[tauri::command]
fn apply_cursor_theme(
    app: tauri::AppHandle,
    theme: String,
    cursors: HashMap<String, String>,
) -> Result<(), String> {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};

    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_SETCURSORS, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    const VALID_ROLES: &[&str] = &[
        "Arrow",
        "Help",
        "AppStarting",
        "Wait",
        "Crosshair",
        "IBeam",
        "NWPen",
        "No",
        "SizeNS",
        "SizeWE",
        "SizeNWSE",
        "SizeNESW",
        "SizeAll",
        "UpArrow",
        "Hand",
        "Person",
        "Pin",
    ];

    let theme_dir = app
        .path()
        .document_dir()
        .map_err(|e| e.to_string())?
        .join("Curses Cursor Manager")
        .join("Cursors")
        .join(&theme)
        .canonicalize()
        .map_err(|e| e.to_string())?;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);

    let (cursor_key, _) = hkcu
        .create_subkey(r"Control Panel\Cursors")
        .map_err(|e| e.to_string())?;

    for (role, filename) in cursors {
        // Don't allow arbitrary registry values from an INF.
        if !VALID_ROLES.contains(&role.as_str()) {
            continue;
        }

        let cursor_path = theme_dir
            .join(filename)
            .canonicalize()
            .map_err(|e| e.to_string())?;

        // Protect against things like ../../some-file.
        if !cursor_path.starts_with(&theme_dir) {
            return Err("Cursor file points outside the theme directory".into());
        }

        let extension = cursor_path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        if extension != "cur" && extension != "ani" {
            return Err(format!(
                "Unsupported cursor file: {}",
                cursor_path.display()
            ));
        }

        cursor_key
            .set_value(&role, &cursor_path.to_string_lossy().to_string())
            .map_err(|e| e.to_string())?;
    }

    // Tell Windows to reload all system cursors.
    unsafe {
        SystemParametersInfoW(
            SPI_SETCURSORS,
            0,
            None,
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .map_err(|e| e.to_string())?;
    }

    Ok(())
}

// Read cursor role -> filename mappings from a cursor theme's install.inf.
#[tauri::command]
fn read_cursor_inf(path: String) -> Result<HashMap<String, String>, String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;

    let mut strings = HashMap::new();
    let mut cursors = HashMap::new();
    let mut section = String::new();

    // Pass 1: collect variables from [Strings].
    for raw_line in text.lines() {
        let line = strip_inf_comment(raw_line).trim();

        if line.is_empty() {
            continue;
        }

        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }

        if section.eq_ignore_ascii_case("Strings") {
            if let Some((key, value)) = line.split_once('=') {
                let key = key.trim().to_ascii_lowercase();
                let value = value.trim().trim_matches('"').replace("\"\"", "\"");

                strings.insert(key, value);
            }
        }
    }

    // Standard Windows cursor scheme ordering.
    const ROLES: [&str; 17] = [
        "Arrow",
        "Help",
        "AppStarting",
        "Wait",
        "Crosshair",
        "IBeam",
        "NWPen",
        "No",
        "SizeNS",
        "SizeWE",
        "SizeNWSE",
        "SizeNESW",
        "SizeAll",
        "UpArrow",
        "Hand",
        "Person",
        "Pin",
    ];

    // Pass 2: read registry entries from supported INF layouts.
    section.clear();

    for raw_line in text.lines() {
        let line = strip_inf_comment(raw_line).trim();

        if line.is_empty() {
            continue;
        }

        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }

        let is_wreg = section.eq_ignore_ascii_case("Wreg");
        let is_scheme_reg = section.eq_ignore_ascii_case("Scheme.Reg");

        if !is_wreg && !is_scheme_reg {
            continue;
        }

        let fields = parse_inf_csv_fields(line);

        // A registry entry normally has:
        // HKCU, subkey, value name, flags, value
        if fields.len() < 5 {
            continue;
        }

        let subkey = fields[1].trim();
        let value_name = fields[2].trim();
        let value = fields[4].trim();

        // Layout 1:
        //
        // [Wreg]
        // HKCU,"Control Panel\Cursors","Arrow",0x00000000,"%pointer%"
        //
        // Layout 2:
        //
        // [Scheme.Reg]
        // HKCU,"Control Panel\Cursors","Arrow",,"%pointer%"
        //
        // Both layouts can contain individual role mappings.
        if subkey.eq_ignore_ascii_case(r"Control Panel\Cursors") {
            if let Some(role) = canonical_cursor_role(value_name) {
                if let Some(filename) = resolve_cursor_filename(value, &strings) {
                    // Explicit role mappings take priority over scheme lists.
                    cursors.insert(role.to_string(), filename);
                }
            }

            continue;
        }

        // Layout 3:
        //
        // [Scheme.Reg]
        // HKCU,"Control Panel\Cursors\Schemes","Scheme Name",,"%pointer%,%help%,..."
        //
        // The value contains a comma-separated list following ROLES order.
        if is_scheme_reg && subkey.eq_ignore_ascii_case(r"Control Panel\Cursors\Schemes") {
            for (role, value) in ROLES.iter().zip(value.split(',')) {
                if let Some(filename) = resolve_cursor_filename(value, &strings) {
                    // Don't overwrite an explicit individual role mapping.
                    cursors.entry((*role).to_string()).or_insert(filename);
                }
            }
        }
    }

    Ok(cursors)
}

#[tauri::command]
fn list_cursor_themes(app: tauri::AppHandle) -> Result<Vec<String>, String> {
    let cursor_dir = app
        .path()
        .document_dir()
        .map_err(|e| e.to_string())?
        .join("Curses Cursor Manager")
        .join("Cursors");

    fs::create_dir_all(&cursor_dir).map_err(|e| e.to_string())?;

    let packcache_dir = app
        .path()
        .document_dir()
        .map_err(|e| e.to_string())?
        .join("Curses Cursor Manager")
        .join("Cache");

    fs::create_dir_all(&packcache_dir).map_err(|e| e.to_string())?;

    let export_dir = app
        .path()
        .document_dir()
        .map_err(|e| e.to_string())?
        .join("Curses Cursor Manager")
        .join("Exported");

    fs::create_dir_all(&export_dir).map_err(|e| e.to_string())?;

    // --------------------------------
    // Find .cursepack files
    // --------------------------------

    let mut packs: Vec<PathBuf> = Vec::new();

    for entry in fs::read_dir(&cursor_dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;

        if !entry.file_type().map_err(|e| e.to_string())?.is_file() {
            continue;
        }

        let path = entry.path();

        let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");

        if extension.eq_ignore_ascii_case("cursepack") {
            packs.push(path);
        }
    }

    // --------------------------------
    // Import every .cursepack
    // --------------------------------

    for pack_path in packs {
        let Some(pack_name) = pack_path.file_stem().and_then(|name| name.to_str()) else {
            continue;
        };

        let theme_dir = cursor_dir.join(pack_name);

        println!("Found .cursepack: {}", pack_path.display());

        // Don't overwrite an existing theme.
        if theme_dir.exists() {
            eprintln!("Theme already exists: {}", pack_name);
            continue;
        }

        let import_result: Result<usize, String> = (|| {
            // --------------------------------
            // Inspect the Cursepack
            // --------------------------------

            let metadata = inspect(&pack_path).map_err(|e| format!("Invalid .cursepack: {e}"))?;

            if metadata.cursors.is_empty() {
                return Err("Pack contains no cursors".into());
            }

            println!("Importing '{}' by {}", metadata.name, metadata.author.name);

            // --------------------------------
            // Decode the Cursepack
            // --------------------------------

            // This restores the original CUR/ANI files,
            // including animation frames and hotspots.
            let extracted_cursors = decode_theme(&pack_path, &theme_dir)
                .map_err(|e| format!("Failed to decode .cursepack: {e}"))?;

            if extracted_cursors.len() != metadata.cursors.len() {
                return Err("Decoded cursor count doesn't match metadata".into());
            }

            // --------------------------------
            // Generate install.inf
            // --------------------------------

            let mut inf = String::new();

            inf.push_str(
                "[Version]\r\n\
                 Signature=\"$Windows NT$\"\r\n\
                 \r\n\
                 [DefaultInstall]\r\n\
                 AddReg=Wreg\r\n\
                 \r\n\
                 [Wreg]\r\n",
            );

            // Use the decoded filenames and metadata roles.
            for (cursor, file_path) in metadata.cursors.iter().zip(&extracted_cursors) {
                let filename = file_path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or("Invalid decoded cursor filename")?;

                let variable = format!("CURSOR_{}", cursor.role);

                inf.push_str(&format!(
                    "HKCU,\"Control Panel\\Cursors\",\"{}\",0x00000000,\"%CUR_DIR%\\%{}%\"\r\n",
                    cursor.role, variable
                ));

                println!("{} -> {}", cursor.role, filename);
            }

            inf.push_str("\r\n[Strings]\r\n");

            // Store the absolute extracted directory.
            inf.push_str(&format!("CUR_DIR=\"{}\"\r\n", theme_dir.to_string_lossy()));

            // Store cursor filenames.
            for (cursor, file_path) in metadata.cursors.iter().zip(&extracted_cursors) {
                let filename = file_path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or("Invalid decoded cursor filename")?;

                let variable = format!("CURSOR_{}", cursor.role);

                inf.push_str(&format!("{}=\"{}\"\r\n", variable, filename));
            }

            let inf_path = theme_dir.join("install.inf");

            fs::write(&inf_path, inf).map_err(|e| format!("Failed to create install.inf: {e}"))?;

            println!("Created: {}", inf_path.display());

            Ok(extracted_cursors.len())
        })();

        // --------------------------------
        // Handle import result
        // --------------------------------

        match import_result {
            Ok(count) => {
                println!("Imported {} cursor(s) from {}", count, pack_name);

                let cache_path = packcache_dir.join(&pack_path.file_name().unwrap_or_default());

                match fs::copy(&pack_path, &cache_path) {
                    Ok(_) => {
                        // Delete the original only after the cache copy succeeds.
                        if let Err(error) = fs::remove_file(&pack_path) {
                            eprintln!("Couldn't delete {}: {}", pack_path.display(), error);
                        }
                    }
                    Err(error) => {
                        eprintln!(
                            "Couldn't cache {}: {}. Original file was preserved.",
                            pack_path.display(),
                            error
                        );
                    }
                }
            }

            Err(error) => {
                eprintln!("Failed to import {}: {}", pack_name, error);

                // Remove incomplete theme.
                let _ = fs::remove_dir_all(&theme_dir);

                // Leave original .cursepack untouched.
            }
        }
    }

    // --------------------------------
    // Return installed theme folders
    // --------------------------------

    let mut themes = Vec::new();

    for entry in fs::read_dir(&cursor_dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;

        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            themes.push(entry.file_name().to_string_lossy().into_owned());
        }
    }

    themes.sort();

    Ok(themes)
}

#[cfg(target_os = "windows")]
use windows::UI::ViewManagement::{UIColorType, UISettings};

#[cfg(target_os = "windows")]
fn color_to_hex(color: windows::UI::Color) -> String {
    format!("#{:02X}{:02X}{:02X}", color.R, color.G, color.B)
}

#[tauri::command]
fn get_accent_palette() -> Result<Vec<String>, String> {
    #[cfg(target_os = "windows")]
    {
        let settings = UISettings::new().map_err(|e| e.to_string())?;

        let colors = [
            UIColorType::AccentDark3,
            UIColorType::AccentDark2,
            UIColorType::AccentDark1,
            UIColorType::Accent,
            UIColorType::AccentLight1,
            UIColorType::AccentLight2,
            UIColorType::AccentLight3,
        ];

        colors
            .iter()
            .map(|color| {
                settings
                    .GetColorValue(*color)
                    .map(color_to_hex)
                    .map_err(|e| e.to_string())
            })
            .collect()
    }

    #[cfg(not(target_os = "windows"))]
    {
        Err("Windows accent colors are only available on Windows".into())
    }
}

// Remove INF comments without treating semicolons inside quotes as comments.
fn strip_inf_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let mut chars = line.char_indices().peekable();

    while let Some((index, ch)) = chars.next() {
        match ch {
            '"' => {
                if in_quotes && chars.peek().is_some_and(|(_, next)| *next == '"') {
                    chars.next();
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ';' if !in_quotes => return &line[..index],
            _ => {}
        }
    }

    line
}

// Parse comma-separated INF fields while respecting quoted values.
fn parse_inf_csv_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                if in_quotes && chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    in_quotes = !in_quotes;
                }
            }
            ',' if !in_quotes => {
                fields.push(field.trim().to_string());
                field.clear();
            }
            _ => field.push(ch),
        }
    }

    fields.push(field.trim().to_string());
    fields
}

// Normalize cursor role names so INF capitalization doesn't matter.
fn canonical_cursor_role(role: &str) -> Option<&'static str> {
    const ROLES: &[&str] = &[
        "Arrow",
        "Help",
        "AppStarting",
        "Wait",
        "Crosshair",
        "IBeam",
        "NWPen",
        "No",
        "SizeNS",
        "SizeWE",
        "SizeNWSE",
        "SizeNESW",
        "SizeAll",
        "UpArrow",
        "Hand",
        "Person",
        "Pin",
    ];

    ROLES
        .iter()
        .copied()
        .find(|candidate| candidate.eq_ignore_ascii_case(role.trim()))
}

// Resolve literal filenames and %variable% references from [Strings].
fn resolve_cursor_filename(value: &str, strings: &HashMap<String, String>) -> Option<String> {
    let mut resolved = value.trim().trim_matches('"').to_string();

    // Resolve known variables. Repeat to support variables that reference
    // other variables, while avoiding infinite substitution loops.
    for _ in 0..16 {
        let mut output = String::new();
        let mut changed = false;
        let mut chars = resolved.char_indices().peekable();

        while let Some((index, ch)) = chars.next() {
            if ch != '%' {
                output.push(ch);
                continue;
            }

            let start = index + ch.len_utf8();

            if let Some(relative_end) = resolved[start..].find('%') {
                let end = start + relative_end;
                let key = resolved[start..end].to_ascii_lowercase();

                if let Some(replacement) = strings.get(&key) {
                    output.push_str(replacement);
                    changed = true;

                    // Skip the closing '%' on the next iteration.
                    while let Some((next_index, _)) = chars.peek() {
                        if *next_index > end {
                            break;
                        }
                        chars.next();
                    }

                    continue;
                }
            }

            output.push('%');
        }

        resolved = output;

        if !changed {
            break;
        }
    }

    // Extract the filename from a path, if present.
    let filename = resolved
        .trim()
        .trim_matches('"')
        .rsplit(['\\', '/'])
        .next()?;

    let lower = filename.to_ascii_lowercase();

    if lower.ends_with(".cur") || lower.ends_with(".ani") {
        Some(filename.to_string())
    } else {
        None
    }
}

// Convert CUR -> PNG or ANI -> APNG for WebView previews.
#[tauri::command]
fn cursor_preview(path: String) -> Result<Vec<u8>, String> {
    let bytes = fs::read(&path).map_err(|e| e.to_string())?;

    match Path::new(&path)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "cur" => cur_to_png(&bytes),
        "ani" => ani_to_apng(&bytes),
        ext => Err(format!("Unsupported cursor format: {ext}")),
    }
}

fn cur_to_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let (_, images) = read_ico(bytes).map_err(|e| e.to_string())?;

    let image = &images[select_largest(&images).ok_or("CUR contains no images")?];

    encode_png(image.width, image.height, &image.pixels)
}

fn ani_to_apng(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let ani = read_ani(bytes).map_err(|e| e.to_string())?;

    let first_step = ani.steps.first().ok_or("ANI contains no frames")?;

    let first_frame = &ani.frames[first_step.frame_index as usize];

    let first_image = &first_frame.images
        [select_largest(&first_frame.images).ok_or("ANI frame contains no images")?];

    let width = first_image.width;
    let height = first_image.height;

    let mut output = Vec::new();

    {
        let mut encoder = png::Encoder::new(&mut output, width, height);

        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);

        encoder
            .set_animated(ani.steps.len() as u32, 0)
            .map_err(|e| e.to_string())?;

        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;

        for step in &ani.steps {
            let frame = &ani.frames[step.frame_index as usize];

            let image = frame
                .images
                .iter()
                .find(|img| img.width == width && img.height == height)
                .ok_or("ANI frame resolution mismatch")?;

            let delay = u16::try_from(step.jiffies).map_err(|_| "ANI frame delay is too large")?;

            writer
                .set_frame_delay(delay, 60)
                .map_err(|e| e.to_string())?;

            writer
                .write_image_data(&image.pixels)
                .map_err(|e| e.to_string())?;
        }

        writer.finish().map_err(|e| e.to_string())?;
    }

    Ok(output)
}

fn encode_png(width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>, String> {
    let mut output = Vec::new();

    {
        let mut encoder = png::Encoder::new(&mut output, width, height);

        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);

        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;

        writer.write_image_data(pixels).map_err(|e| e.to_string())?;

        writer.finish().map_err(|e| e.to_string())?;
    }

    Ok(output)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_shell::init())
        .setup(|app| {
            // create_dir_all also creates the parent app-data directory.
            let cursor_dir = app.path().document_dir()?.join("Curses Cursor Manager").join("Cursors");
            fs::create_dir_all(&cursor_dir)?;

            println!("Cursor folder: {}", cursor_dir.display());

            #[cfg(target_os = "windows")]
            if let Some(window) = app.get_webview_window("main") {
                // Mica is cosmetic, so don't crash the app if it can't be applied.
                if let Err(error) = apply_mica(&window, None) {
                    eprintln!("Failed to apply Mica: {error}");
                }
            }

            Ok(())
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_fs::init())
        .invoke_handler(tauri::generate_handler![
            cursor_preview,
            read_cursor_inf,
            apply_cursor_theme,
            list_cursor_themes,
            get_accent_palette,
            commands::context_menu::show_context_menu,
            commands::cursepack::inspect_cursepack,
            commands::cursepack::decode_cursepack,
            commands::cursepack::encode_cursepack
        ])
        .run(tauri::generate_context!())
        .expect("error while running Tauri application");
}
