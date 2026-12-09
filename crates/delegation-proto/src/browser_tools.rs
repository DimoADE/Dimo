//! Shared built-in browser MCP tool definitions and helpers for both
//! `dimo-server` (`product_mcp`) and the `dimo-mcp` companion.

use serde_json::{Value, json};

pub const BROWSER_TOOL_NAMES: &[&str] = &[
    "browser_list_tabs",
    "browser_open_tab",
    "browser_navigate",
    "browser_close_tab",
    "browser_snapshot",
    "browser_console_messages",
    "browser_screenshot",
    "browser_prefer",
    "browser_click",
    "browser_hover",
    "browser_type",
    "browser_press_key",
    "browser_select_option",
    "browser_eval",
];

pub const BROWSER_READ_ONLY_TOOLS: &[&str] = &[
    "browser_list_tabs",
    "browser_snapshot",
    "browser_console_messages",
    "browser_screenshot",
];

pub fn is_browser_tool(name: &str) -> bool {
    BROWSER_TOOL_NAMES.contains(&name)
}

/// Returns MCP `tools/list` schemas for Dimo's built-in browser tools.
/// When `include_eval` is `false`, `browser_eval` is omitted.
pub fn browser_tool_schemas(include_eval: bool) -> Vec<Value> {
    let mut tools = vec![
        json!({
            "name": "browser_list_tabs",
            "description": "List pages in Dimo's built-in browser. Reading a page requires the user to share that tab.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "browser_open_tab",
            "description": "Open a new built-in browser tab on an http(s) address and wait for initial load.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": true
            },
            "inputSchema": {
                "type": "object",
                "required": ["url"],
                "properties": {
                    "url": {
                        "type": "string",
                        "description": "http(s) URL to open"
                    },
                    "profileId": {
                        "type": "string",
                        "description": "Optional browser profile ID"
                    },
                    "waitForLoad": {
                        "type": "boolean",
                        "description": "Wait for page load to settle (default: true)"
                    }
                }
            }
        }),
        json!({
            "name": "browser_navigate",
            "description": "Point an existing shared tab at a new http(s) address and wait for load.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": true
            },
            "inputSchema": {
                "type": "object",
                "required": ["url"],
                "properties": {
                    "tabId": {
                        "type": "string",
                        "description": "Target tab ID. Optional when only one browser tab is open."
                    },
                    "url": {
                        "type": "string",
                        "description": "http(s) URL to navigate to"
                    },
                    "waitForLoad": {
                        "type": "boolean",
                        "description": "Wait for page load to settle (default: true)"
                    }
                }
            }
        }),
        json!({
            "name": "browser_close_tab",
            "description": "Close a built-in browser tab.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "required": ["tabId"],
                "properties": {
                    "tabId": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "browser_snapshot",
            "description": "Read a shared tab as an ARIA accessibility tree. Refs like e1 and the generation token are valid until the next snapshot or navigation.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tabId": {
                        "type": "string",
                        "description": "Target tab ID. Optional when only one browser tab is open."
                    },
                    "maxChars": {
                        "type": "integer",
                        "description": "Character budget for the tree (4000-120000)."
                    }
                }
            }
        }),
        json!({
            "name": "browser_console_messages",
            "description": "Read console messages and uncaught page errors recorded on a shared tab since the last navigation.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tabId": {
                        "type": "string",
                        "description": "Target tab ID. Optional when only one browser tab is open."
                    },
                    "since": {
                        "type": "integer",
                        "description": "Cursor from a previous browser_console_messages call; only newer messages are returned."
                    },
                    "minLevel": {
                        "type": "string",
                        "enum": ["debug", "log", "info", "warn", "error"],
                        "description": "Minimum severity level to include."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of entries to return (1-200)."
                    }
                }
            }
        }),
        json!({
            "name": "browser_screenshot",
            "description": "Capture the visible viewport of a shared tab, or crop to one snapshot ref. Optionally sample a contact sheet over a time window or apply deterministic rendering preferences.",
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tabId": {
                        "type": "string",
                        "description": "Target tab ID. Optional when only one browser tab is open."
                    },
                    "generation": {
                        "type": "string",
                        "description": "Snapshot generation token when cropping to a specific ref."
                    },
                    "ref": {
                        "type": "string",
                        "description": "Snapshot ref (e.g. e4) to scroll into view and crop."
                    },
                    "maxWidth": {
                        "type": "integer",
                        "description": "Maximum output image width in pixels (default 1280)."
                    },
                    "format": {
                        "type": "string",
                        "enum": ["png", "jpeg"],
                        "description": "Output image format (default png)."
                    },
                    "overMs": {
                        "type": "integer",
                        "description": "Optional contact-sheet burst window in milliseconds (up to 10000). When paired with everyMs, samples frames across the window and composes a single contact sheet."
                    },
                    "everyMs": {
                        "type": "integer",
                        "description": "Optional frame sampling interval in milliseconds (minimum 50) for contact-sheet burst capture."
                    },
                    "reducedMotion": {
                        "type": "boolean",
                        "description": "When true, disables CSS transitions/animations and finishes active web animations before capturing."
                    },
                    "colorScheme": {
                        "type": "string",
                        "enum": ["light", "dark", "no-preference"],
                        "description": "Optional deterministic color scheme override applied before capturing."
                    }
                }
            }
        }),
        json!({
            "name": "browser_prefer",
            "description": "Apply deterministic rendering preferences (prefers-reduced-motion, prefers-color-scheme) on a shared tab and wait for two animation frames to settle.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tabId": {
                        "type": "string",
                        "description": "Target tab ID. Optional when only one browser tab is open."
                    },
                    "reducedMotion": {
                        "type": "boolean",
                        "description": "When true, forces prefers-reduced-motion: reduce, zeroes CSS transition/animation durations, and finishes active animations."
                    },
                    "colorScheme": {
                        "type": "string",
                        "enum": ["light", "dark", "no-preference"],
                        "description": "Override prefers-color-scheme and document color-scheme (\"light\", \"dark\", or \"no-preference\")."
                    },
                    "settle": {
                        "type": "boolean",
                        "description": "Wait two requestAnimationFrame ticks for styles and layout to settle (default: true)."
                    }
                }
            }
        }),
        json!({
            "name": "browser_click",
            "description": "Click a snapshot ref on a control-shared tab. Scrolls into view first.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "required": ["ref", "generation"],
                "properties": {
                    "tabId": {
                        "type": "string",
                        "description": "Target tab ID. Optional when only one browser tab is open."
                    },
                    "ref": { "type": "string" },
                    "generation": { "type": "string" },
                    "button": {
                        "type": "string",
                        "enum": ["left", "middle", "right"]
                    },
                    "doubleClick": { "type": "boolean" }
                }
            }
        }),
        json!({
            "name": "browser_hover",
            "description": "Move pointer over a snapshot ref on a control-shared tab without clicking.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "required": ["ref", "generation"],
                "properties": {
                    "tabId": {
                        "type": "string",
                        "description": "Target tab ID. Optional when only one browser tab is open."
                    },
                    "ref": { "type": "string" },
                    "generation": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "browser_type",
            "description": "Fill text (or an out-of-band secretRef handle) into an input, textarea, or contenteditable snapshot ref on a control-shared tab.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "required": ["ref", "generation"],
                "properties": {
                    "tabId": {
                        "type": "string",
                        "description": "Target tab ID. Optional when only one browser tab is open."
                    },
                    "ref": { "type": "string" },
                    "generation": { "type": "string" },
                    "text": {
                        "type": "string",
                        "description": "Text to type into the target element. Required unless secretRef is provided."
                    },
                    "secretRef": {
                        "type": "string",
                        "description": "Opaque secret handle returned by request_secret (resolved out-of-band by Dimo Host without exposing plaintext in model context)."
                    },
                    "submit": {
                        "type": "boolean",
                        "description": "Press Enter / submit the enclosing form after filling text."
                    }
                }
            }
        }),
        json!({
            "name": "browser_press_key",
            "description": "Send a keyboard key (e.g. Enter, Escape, Tab, ArrowDown) to a snapshot ref or the active element on a control-shared tab.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "required": ["generation", "key"],
                "properties": {
                    "tabId": {
                        "type": "string",
                        "description": "Target tab ID. Optional when only one browser tab is open."
                    },
                    "generation": { "type": "string" },
                    "key": { "type": "string" },
                    "ref": {
                        "type": "string",
                        "description": "Optional ref to focus before pressing the key."
                    }
                }
            }
        }),
        json!({
            "name": "browser_select_option",
            "description": "Select an option by value or visible label on a <select> snapshot ref on a control-shared tab.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "required": ["ref", "generation", "value"],
                "properties": {
                    "tabId": {
                        "type": "string",
                        "description": "Target tab ID. Optional when only one browser tab is open."
                    },
                    "ref": { "type": "string" },
                    "generation": { "type": "string" },
                    "value": { "type": "string" }
                }
            }
        }),
    ];

    if include_eval {
        tools.push(json!({
            "name": "browser_eval",
            "description": "Run JavaScript on a control-shared tab. Depending on user settings, the snippet is either confirmed by the user or executed directly.",
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": true,
                "idempotentHint": false,
                "openWorldHint": false
            },
            "inputSchema": {
                "type": "object",
                "required": ["code"],
                "properties": {
                    "tabId": {
                        "type": "string",
                        "description": "Target tab ID. Optional when only one browser tab is open."
                    },
                    "code": { "type": "string" }
                }
            }
        }));
    }

    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_tool_schemas_match_names_and_eval_toggle() {
        let all = browser_tool_schemas(true);
        assert_eq!(all.len(), 14);
        assert_eq!(BROWSER_TOOL_NAMES.len(), 14);
        for name in BROWSER_TOOL_NAMES {
            assert!(is_browser_tool(name));
            assert!(
                all.iter().any(|t| t["name"] == *name),
                "missing schema for {name}"
            );
        }
        let no_eval = browser_tool_schemas(false);
        assert_eq!(no_eval.len(), 13);
        assert!(!no_eval.iter().any(|t| t["name"] == "browser_eval"));
    }
}
