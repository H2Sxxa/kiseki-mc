//! Runtime Minecraft version detection (patterned after `crema/src/versions/mod.rs`).

use std::sync::OnceLock;

use mocha_jvm::NativeContext;
use mocha_jvm::jni::objects::{JByteArray, JString, JValue};

/// Parsed Minecraft semantic version (e.g. `26.4` or `26.4.1`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct McVersion {
    /// Year-based major version (e.g. `26`).
    pub major: u32,
    /// Quarterly drop minor version (e.g. `4`).
    pub minor: u32,
    /// Hotfix patch version (e.g. `1`).
    pub patch: u32,
    /// Raw detected version string.
    pub raw: String,
}

impl McVersion {
    /// Parses a version string such as `"26.4"`, `"26.4.1"`, or `"26.4-pre1"`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let core = trimmed.split(['-', ' ', '_']).next().unwrap_or(trimmed);
        let mut nums = core.split('.').filter_map(|p| p.parse::<u32>().ok());
        let major = nums.next()?;
        let minor = nums.next().unwrap_or(0);
        let patch = nums.next().unwrap_or(0);
        Some(Self {
            major,
            minor,
            patch,
            raw: trimmed.to_string(),
        })
    }

    /// Fallback when version detection fails.
    pub fn unknown() -> Self {
        Self {
            major: 0,
            minor: 0,
            patch: 0,
            raw: "unknown".to_string(),
        }
    }

    /// Returns `true` if this version satisfies the `26.4+` baseline.
    pub const fn is_supported_26_4_plus(&self) -> bool {
        self.major > 26 || (self.major == 26 && self.minor >= 4)
    }
}

static DETECTED: OnceLock<McVersion> = OnceLock::new();

/// Detects and caches the running Minecraft version on startup.
pub fn init_detected_version(ctx: &mut NativeContext) -> &'static McVersion {
    DETECTED.get_or_init(|| detect_mc_version(ctx))
}

/// Returns the cached Minecraft version if already detected.
pub fn detected_version() -> Option<&'static McVersion> {
    DETECTED.get()
}

fn detect_mc_version(ctx: &mut NativeContext) -> McVersion {
    if let Ok(env_ver) = std::env::var("KISEKI_MC_VERSION")
        && let Some(parsed) = McVersion::parse(&env_ver)
    {
        return parsed;
    }

    if let Some(id) = read_shared_constants_version(ctx)
        && let Some(parsed) = McVersion::parse(&id)
    {
        return parsed;
    }

    if let Some(json) = read_classpath_version_json(ctx)
        && let Some(id) = extract_json_string_field(&json, "id")
        && let Some(parsed) = McVersion::parse(&id)
    {
        return parsed;
    }

    McVersion::unknown()
}

fn read_shared_constants_version(ctx: &mut NativeContext) -> Option<String> {
    let mut env = ctx.env().ok()?;
    let ver_obj = env
        .call_static_method(
            "net/minecraft/SharedConstants",
            "getCurrentVersion",
            "()Lnet/minecraft/WorldVersion;",
            &[],
        )
        .ok()
        .and_then(|v| v.l().ok());
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    let ver_obj = ver_obj?;
    if ver_obj.is_null() {
        return None;
    }
    for method in ["id", "name"] {
        if let Ok(val) = env.call_method(&ver_obj, method, "()Ljava/lang/String;", &[])
            && let Ok(s_obj) = val.l()
            && !s_obj.is_null()
            && let Ok(jstr) = env.get_string(&JString::from(s_obj))
        {
            let s: String = jstr.into();
            if !s.is_empty() {
                return Some(s);
            }
        }
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    }
    None
}

fn read_classpath_version_json(ctx: &mut NativeContext) -> Option<String> {
    let mut env = ctx.env().ok()?;
    let thread = env
        .call_static_method(
            "java/lang/Thread",
            "currentThread",
            "()Ljava/lang/Thread;",
            &[],
        )
        .ok()?
        .l()
        .ok()?;
    let loader = env
        .call_method(
            &thread,
            "getContextClassLoader",
            "()Ljava/lang/ClassLoader;",
            &[],
        )
        .ok()?
        .l()
        .ok()?;
    let path = env.new_string("version.json").ok()?;
    let stream = env
        .call_method(
            &loader,
            "getResourceAsStream",
            "(Ljava/lang/String;)Ljava/io/InputStream;",
            &[JValue::Object(&path)],
        )
        .ok()?
        .l()
        .ok()?;
    if stream.is_null() {
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        return None;
    }
    let bytes_obj = env
        .call_method(&stream, "readAllBytes", "()[B", &[])
        .ok()?
        .l()
        .ok()?;
    let _ = env.call_method(&stream, "close", "()V", &[]);
    if bytes_obj.is_null() {
        return None;
    }
    let raw = env.convert_byte_array(&JByteArray::from(bytes_obj)).ok()?;
    String::from_utf8(raw).ok()
}

fn extract_json_string_field(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let idx = json.find(&needle)?;
    let rest = &json[idx + needle.len()..];
    let colon = rest.find(':')?;
    let after_colon = rest[colon + 1..].trim_start();
    let after_quote = after_colon.strip_prefix('"')?;
    let end = after_quote.find('"')?;
    Some(after_quote[..end].to_string())
}
