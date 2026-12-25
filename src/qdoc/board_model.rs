// Stub for Quiet's board model (s1dashu/quiet-md @36fbe1d, MIT © 2026
// s1dashu; upstream crates/core/src/board_model.rs + whiteboard.rs).
// The Excalidraw engine is not ported in this slice: a board block keeps
// its scene JSON verbatim, so an unedited document round-trips byte for
// byte and no board data is ever silently dropped. Only what the
// document model and editor core ask for is provided: element count,
// plain text (search), height, scene in/out. See THIRD_PARTY.md.

pub const DEFAULT_HEIGHT: f32 = 360.;

/// One scene element, reduced to the text search sees.
#[derive(Clone, Debug, PartialEq)]
pub struct BoardElement {
    pub text: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Board {
    /// Non-deleted elements, in scene order.
    pub elements: Vec<BoardElement>,
    pub height: f32,
    /// The scene JSON exactly as read; written back verbatim.
    scene: String,
}

impl Default for Board {
    fn default() -> Self {
        Board {
            elements: vec![],
            height: DEFAULT_HEIGHT,
            scene: "{\"elements\":[],\"files\":{}}".into(),
        }
    }
}

impl Board {
    /// The document form (`{"elements":[…],"files":{…}}`); None when it
    /// isn't scene JSON (the element then stays verbatim as Raw, exactly
    /// as upstream leaves a scene it cannot read).
    pub fn from_scene(json: &str, height: f32) -> Option<Board> {
        let v: serde_json::Value = serde_json::from_str(json).ok()?;
        let els = v.get("elements")?.as_array()?;
        let elements = els
            .iter()
            .filter(|e| e.get("isDeleted").and_then(|d| d.as_bool()) != Some(true))
            .map(|e| {
                let text = match e.get("type").and_then(|t| t.as_str()) {
                    Some("text") => e
                        .get("originalText")
                        .or_else(|| e.get("text"))
                        .and_then(|t| t.as_str())
                        .map(str::to_string),
                    Some("frame") => e.get("name").and_then(|t| t.as_str()).map(str::to_string),
                    _ => None,
                };
                BoardElement { text }
            })
            .collect();
        Some(Board {
            elements,
            height,
            scene: json.to_string(),
        })
    }

    pub fn scene_json(&self) -> String {
        self.scene.clone()
    }

    /// Rough heap size, for the editor core's undo budget.
    pub fn scene_len(&self) -> usize {
        self.scene.len()
    }

    /// What search sees: text elements' original text and frame names.
    pub fn plain_text(&self) -> String {
        self.elements
            .iter()
            .filter_map(|e| e.text.as_deref())
            .filter(|t| !t.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }
}
