use std::fs;
use std::path::{Path, PathBuf};

use crate::model::Project;

const RUNTIME_JS: &str = include_str!("../../../src/js/runtime.js");

fn collect_asset_paths(project: &Project) -> Vec<String> {
    let mut paths = Vec::new();
    for scene in &project.scenes {
        for obj in &scene.objects {
            let is_asset = matches!(obj.object_type, crate::model::ObjectType::Image | crate::model::ObjectType::Video | crate::model::ObjectType::Audio | crate::model::ObjectType::Svg);
            if is_asset && !obj.content.is_empty() {
                if !paths.contains(&obj.content) {
                    paths.push(obj.content.clone());
                }
            }
        }
    }
    paths
}

fn encode_file_base64(path: &str) -> Option<String> {
    let data = fs::read(path).ok()?;
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("png")
        .to_lowercase();
    let mime = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "avi" => "video/x-msvideo",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        _ => "application/octet-stream",
    };
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&data);
    Some(format!("data:{};base64,{}", mime, b64))
}

/// JSON that is safe to place inside a <script> block. `<` only ever occurs
/// inside JSON strings, where `\u003c` means the same character, so neither
/// `</script>` nor `<!--` can reach the HTML parser.
fn script_json<T: serde::Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string(value)
        .map(|json| json.replace('<', "\\u003c"))
        .map_err(|e| format!("JSON error: {}", e))
}

/// Text that is safe inside an HTML element such as <title>.
fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn export_single_file(
    project: &Project,
    output_path: &str,
    autoplay: bool,
    loop_playback: bool,
) -> Result<(), String> {
    let mut project_clone = project.clone();
    project_clone.export_settings.autoplay = autoplay;
    project_clone.export_settings.loop_playback = loop_playback;
    // The player never reads it, and a connection string can hold a password.
    project_clone.data_source = None;

    let project_json = script_json(&project_clone)?;

    let mut assets = serde_json::Map::new();
    for path in collect_asset_paths(&project_clone) {
        if let Some(data_uri) = encode_file_base64(&path) {
            assets.insert(path, data_uri.into());
        }
    }
    let assets_json = script_json(&assets)?;

    let boot_line = if autoplay {
        "engine.play();".to_string()
    } else {
        "canvas.addEventListener('click', function() { engine.play(); }, { once: true });".to_string()
    };

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>{title}</title>
  <style>
    * {{ margin: 0; padding: 0; box-sizing: border-box; }}
    body {{ background: #000; display: flex; justify-content: center; align-items: center; min-height: 100vh; overflow: hidden; }}
    canvas {{ max-width: 100%; max-height: 100vh; cursor: pointer; }}
    .click-hint {{ position: absolute; bottom: 20px; color: #666; font-family: system-ui; font-size: 14px; pointer-events: none; }}
  </style>
</head>
<body>
  <canvas id="stage" width="{width}" height="{height}"></canvas>
  {hint}
  <script>
{runtime}
  </script>
  <script>
    var PROJECT = {project_json};
    var ASSETS = {assets_json};
    var canvas = document.getElementById('stage');
    var engine = new CitCatRuntime(canvas, PROJECT, ASSETS);
    {boot}
  </script>
</body>
</html>"#,
        title = escape_html(&project_clone.meta.name),
        width = project_clone.meta.width,
        height = project_clone.meta.height,
        runtime = RUNTIME_JS,
        project_json = project_json,
        assets_json = assets_json,
        boot = boot_line,
        hint = if autoplay { "" } else { "<div class=\"click-hint\">Click to start</div>" },
    );

    fs::write(output_path, html).map_err(|e| format!("Failed to write: {}", e))?;
    Ok(())
}

pub fn export_folder(
    project: &Project,
    output_dir: &str,
    autoplay: bool,
    loop_playback: bool,
) -> Result<(), String> {
    let dir = PathBuf::from(output_dir);
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create dir: {}", e))?;

    let assets_dir = dir.join("assets");
    let _ = fs::create_dir_all(&assets_dir);

    let mut project_clone = project.clone();
    project_clone.export_settings.autoplay = autoplay;
    project_clone.export_settings.loop_playback = loop_playback;
    // The player never reads it, and a connection string can hold a password.
    project_clone.data_source = None;

    let asset_paths = collect_asset_paths(&project_clone);
    for path in &asset_paths {
        let src = Path::new(path);
        if src.exists() {
            if let Some(filename) = src.file_name() {
                let dest = assets_dir.join(filename);
                let _ = fs::copy(src, &dest);
                for scene in &mut project_clone.scenes {
                    for obj in &mut scene.objects {
                        if obj.content == *path {
                            obj.content = format!("assets/{}", filename.to_string_lossy());
                        }
                    }
                }
            }
        }
    }

    let project_json = serde_json::to_string_pretty(&project_clone)
        .map_err(|e| format!("JSON error: {}", e))?;
    fs::write(dir.join("project.json"), &project_json)
        .map_err(|e| format!("Failed to write project.json: {}", e))?;

    fs::write(dir.join("runtime.js"), RUNTIME_JS)
        .map_err(|e| format!("Failed to write runtime.js: {}", e))?;

    let boot_line = if autoplay {
        "engine.play();".to_string()
    } else {
        "canvas.addEventListener('click', function() { engine.play(); }, { once: true });".to_string()
    };

    let index_html = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <title>{title}</title>
  <style>
    * {{ margin: 0; padding: 0; box-sizing: border-box; }}
    body {{ background: #000; display: flex; justify-content: center; align-items: center; min-height: 100vh; overflow: hidden; }}
    canvas {{ max-width: 100%; max-height: 100vh; cursor: pointer; }}
    .click-hint {{ position: absolute; bottom: 20px; color: #666; font-family: system-ui; font-size: 14px; pointer-events: none; }}
  </style>
</head>
<body>
  <canvas id="stage" width="{width}" height="{height}"></canvas>
  {hint}
  <script src="runtime.js"></script>
  <script>
    fetch('project.json')
      .then(function(r) {{ return r.json(); }})
      .then(function(project) {{
        var canvas = document.getElementById('stage');
        var engine = new CitCatRuntime(canvas, project, null);
        {boot}
      }});
  </script>
</body>
</html>"#,
        title = escape_html(&project_clone.meta.name),
        width = project_clone.meta.width,
        height = project_clone.meta.height,
        boot = boot_line,
        hint = if autoplay { "" } else { "<div class=\"click-hint\">Click to start</div>" },
    );

    fs::write(dir.join("index.html"), index_html)
        .map_err(|e| format!("Failed to write index.html: {}", e))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Project;

    #[test]
    fn test_export_single_file() {
        let project = Project::new("Test Export", 1920, 1080, 30);
        let dir = std::env::temp_dir();
        let path = dir.join("citcat_test_export.html");
        let path_str = path.to_string_lossy().to_string();

        let result = export_single_file(&project, &path_str, false, false);
        assert!(result.is_ok(), "Export failed: {:?}", result);

        let content = fs::read_to_string(&path).expect("read exported file");
        assert!(content.contains("<!DOCTYPE html>"));
        assert!(content.contains("CitCatRuntime"));
        assert!(content.contains("Test Export"));
        assert!(content.contains("1920"));

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn test_export_folder() {
        let project = Project::new("Folder Test", 1920, 1080, 30);
        let dir = std::env::temp_dir().join("citcat_test_folder_export");
        let dir_str = dir.to_string_lossy().to_string();

        let result = export_folder(&project, &dir_str, true, false);
        assert!(result.is_ok(), "Export failed: {:?}", result);

        assert!(dir.join("index.html").exists());
        assert!(dir.join("runtime.js").exists());
        assert!(dir.join("project.json").exists());

        let index = fs::read_to_string(dir.join("index.html")).unwrap();
        assert!(index.contains("Folder Test"));
        assert!(index.contains("engine.play()"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_exports_do_not_contain_the_data_source() {
        use crate::model::{DataSource, DataSourceType};

        let mut project = Project::new("Data source", 640, 480, 30);
        project.data_source = Some(DataSource {
            source_type: DataSourceType::Postgres,
            connection: "postgres://demo:FAKE-PASSWORD-123@db.example.invalid/shop".into(),
            table: "private_customers".into(),
            preview_row: 0,
        });
        // Batch export hands the exporter a resolved copy of the project.
        let resolved = crate::export::resolve_bindings(&project, &serde_json::Map::new());

        let root = std::env::temp_dir().join("citcat_test_no_data_source");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let single = root.join("single.html");
        let folder = root.join("folder");

        for input in [&project, &resolved] {
            export_single_file(input, &single.to_string_lossy(), false, false).unwrap();
            export_folder(input, &folder.to_string_lossy(), false, false).unwrap();

            for file in [
                single.clone(),
                folder.join("index.html"),
                folder.join("project.json"),
            ] {
                let text = fs::read_to_string(&file).unwrap();
                for secret in ["FAKE-PASSWORD-123", "db.example.invalid", "private_customers"] {
                    assert!(!text.contains(secret), "{secret} in {}", file.display());
                }
            }
        }
        // Only the exported copy loses it; the open project keeps its source.
        assert!(project.data_source.is_some());

        let _ = fs::remove_dir_all(&root);
    }

    /// Text that ends the surrounding <script> block if written out raw.
    const HOSTILE: &str = "</script><script>window.pwned=1</script><!--<script>";

    fn hostile_project() -> Project {
        use crate::model::{BindTransform, DataBinding, ObjectType, SceneObject};

        let mut project = Project::new(&format!("</title>{}", HOSTILE), 640, 480, 30);
        let mut text = SceneObject::new(ObjectType::Text, HOSTILE, 640, 480);
        text.data_bindings
            .push(DataBinding::new("content", "label", BindTransform::None));
        project.scenes[0].objects.push(text);

        // The value arrives from a data row, as in batch export.
        let mut row = serde_json::Map::new();
        row.insert("label".into(), HOSTILE.into());
        crate::export::resolve_bindings(&project, &row)
    }

    fn script_var(html: &str, name: &str) -> serde_json::Value {
        let prefix = format!("var {} = ", name);
        let line = html
            .lines()
            .find_map(|l| l.trim().strip_prefix(&prefix))
            .expect("variable line");
        serde_json::from_str(line.strip_suffix(';').unwrap()).expect("valid JSON")
    }

    #[test]
    fn test_single_file_data_cannot_close_script_or_title() {
        let project = hostile_project();
        let path = std::env::temp_dir().join("citcat_test_escape.html");
        export_single_file(&project, &path.to_string_lossy(), false, false).unwrap();
        let html = fs::read_to_string(&path).unwrap();
        let _ = fs::remove_file(&path);

        // Only the exporter's own two script blocks and one title.
        assert_eq!(html.matches("<script").count(), 2);
        assert_eq!(html.matches("</script").count(), 2);
        assert_eq!(html.matches("</title").count(), 1);
        // The project itself is unchanged once the browser reads it.
        assert_eq!(
            script_var(&html, "PROJECT"),
            serde_json::to_value(&project).unwrap()
        );
    }

    // `<` and `>` are not legal in Windows file names.
    #[cfg(unix)]
    #[test]
    fn test_single_file_asset_path_cannot_close_script() {
        use crate::model::{ObjectType, SceneObject};

        let root = std::env::temp_dir().join("citcat_test_escape_assets");
        let dir = root.join("a<");
        fs::create_dir_all(&dir).unwrap();
        let asset = dir.join("script>\n\"b.png");
        fs::write(&asset, b"png").unwrap();
        let asset_str = asset.to_string_lossy().to_string();

        let mut project = Project::new("Assets", 640, 480, 30);
        let mut image = SceneObject::new(ObjectType::Image, "img", 640, 480);
        image.content = asset_str.clone();
        project.scenes[0].objects.push(image);

        let path = root.join("out.html");
        export_single_file(&project, &path.to_string_lossy(), false, false).unwrap();
        let html = fs::read_to_string(&path).unwrap();
        let _ = fs::remove_dir_all(&root);

        assert_eq!(html.matches("</script").count(), 2);
        assert_eq!(
            script_var(&html, "ASSETS")[&asset_str],
            "data:image/png;base64,cG5n"
        );
    }

    #[test]
    fn test_folder_export_title_cannot_inject_markup() {
        let dir = std::env::temp_dir().join("citcat_test_escape_folder");
        export_folder(&hostile_project(), &dir.to_string_lossy(), true, false).unwrap();
        let index = fs::read_to_string(dir.join("index.html")).unwrap();
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(index.matches("<script").count(), 2);
        assert_eq!(index.matches("</script").count(), 2);
        assert_eq!(index.matches("</title").count(), 1);
    }
}
