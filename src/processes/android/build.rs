//! Share the Android resource catalog with the Rust remote-control surface.
use quick_xml::{Reader, events::Event};
use std::{collections::BTreeMap, env, error::Error, fmt::Write, fs, path::PathBuf};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
type Strings = BTreeMap<String, String>;

fn catalog(folder: &str) -> Result<Strings> {
    let path = format!("../../../packaging/android/res/{folder}/strings.xml");
    println!("cargo:rerun-if-changed={path}");
    let xml = fs::read_to_string(path)?;
    let mut reader = Reader::from_str(&xml);
    let mut entries = Strings::new();
    loop {
        match reader.read_event()? {
            Event::Eof => return Ok(entries),
            Event::Start(tag) if tag.name().as_ref() == b"string" => {
                let key = resource_name(&tag)?;
                let value = reader.read_text(tag.name())?;
                insert(&mut entries, &key, &value.decode()?)?;
            }
            _ => {}
        }
    }
}

fn resource_name(tag: &quick_xml::events::BytesStart<'_>) -> Result<String> {
    let name = tag
        .try_get_attribute("name")?
        .ok_or("Missing resource name")?;
    Ok(String::from_utf8(name.value.into_owned())?)
}

fn insert(entries: &mut Strings, key: &str, value: &str) -> Result<()> {
    if !key
        .bytes()
        .all(|c| c.is_ascii_lowercase() || c == b'_' || c.is_ascii_digit())
    {
        return Err(format!("Invalid resource key {key}").into());
    }
    let text = quick_xml::escape::unescape(value)?.into_owned();
    if text.trim().is_empty() || entries.insert(key.to_owned(), text).is_some() {
        return Err(format!("Empty or duplicate string {key}").into());
    }
    Ok(())
}

fn main() -> Result<()> {
    let en = catalog("values")?;
    let ru = catalog("values-ru")?;
    if en.keys().ne(ru.keys()) {
        return Err("Missing Android translation".into());
    }
    let out = PathBuf::from(env::var("OUT_DIR")?);
    fs::write(out.join("strings.rs"), bindings(&en, &ru)?)?;
    Ok(())
}

fn bindings(en: &Strings, ru: &Strings) -> Result<String> {
    let mut code = String::from("impl Language {\n");
    for (name, english) in en {
        if let Some(method) = name.strip_prefix("remote_") {
            if !matches!(method, "left" | "right" | "pad_hint" | "middle") {
                code.push_str("#[cfg(target_os = \"android\")]\n");
            }
            let russian = &ru[name];
            writeln!(
                code,
                "fn {method}(self)->&'static str {{if self.0 {{ {russian:?} }} else {{ {english:?} }} }}"
            )?;
        }
    }
    code.push_str("}\n");
    Ok(code)
}
