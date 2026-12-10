use chrono::Utc;

pub const SCOPE_PREFIX: &str = "s_";
pub const ENTRY_PREFIX: &str = "e_";
pub const PROVENANCES: [&str; 3] = ["user", "agent-web", "agent-derived"];
pub const DEFAULT_KIND: &str = "reference";
pub const STATE_KIND: &str = "state";
pub const BY_USER: &str = "user";
pub const BY_AGENT: &str = "agent";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub id: String,
    pub name: String,
    pub description: String,
    pub parents: Vec<String>,
    pub aliases: Vec<String>,
    pub created: String,
    pub playbook: String,
    pub playbook_by: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub scopes: Vec<String>,
    pub exclude: Vec<String>,
    pub sources: Vec<String>,
    pub provenance: String,
    pub verified_at: Option<String>,
    pub review_after: Option<String>,
    pub created: String,
    pub updated: String,
    pub body: String,
}

pub fn today() -> String {
    Utc::now().format("%Y-%m-%d").to_string()
}

pub fn new_id(prefix: &str) -> String {
    let random = uuid::Uuid::new_v4().simple().to_string();
    format!("{}{}", prefix, &random[..8])
}

pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn valid_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("a scope name cannot be empty".to_string());
    }
    if name
        .chars()
        .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
    {
        Ok(())
    } else {
        Err(format!(
            "'{}' is not a scope name: use letters, digits, - and _ (a dot separates the levels of a path)",
            name
        ))
    }
}

fn split_front(text: &str) -> Result<(Vec<(String, String)>, String), String> {
    let text = text
        .strip_prefix('\u{feff}')
        .unwrap_or(text)
        .replace("\r\n", "\n");
    let rest = text
        .strip_prefix("---\n")
        .ok_or("no frontmatter: the file must start with a --- line")?;
    let (head, body) = match rest.split_once("\n---\n") {
        Some(parts) => parts,
        None => (
            rest.strip_suffix("\n---")
                .ok_or("the frontmatter is never closed with a --- line")?,
            "",
        ),
    };

    let fields = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim().to_string(), value.trim().to_string()))
        .collect();
    Ok((fields, body.trim().to_string()))
}

fn field<'a>(fields: &'a [(String, String)], key: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

fn parse_list(value: &str) -> Vec<String> {
    let value = value.trim();
    let inner = value
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(value);
    inner
        .split(',')
        .map(|item| item.trim().replace("%2C", ",").replace("%25", "%"))
        .filter(|item| !item.is_empty())
        .collect()
}

fn render_list(items: &[String]) -> String {
    format!(
        "[{}]",
        items
            .iter()
            .map(|item| item.replace('%', "%25").replace(',', "%2C"))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn optional(fields: &[(String, String)], key: &str) -> Option<String> {
    field(fields, key)
        .map(str::to_string)
        .filter(|value| !value.is_empty())
}

impl Scope {
    pub fn render(&self) -> String {
        let mut text = String::from("---\n");
        text.push_str(&format!("name: {}\n", self.name));
        text.push_str(&format!("description: {}\n", one_line(&self.description)));
        text.push_str(&format!("parents: {}\n", render_list(&self.parents)));
        text.push_str(&format!("aliases: {}\n", render_list(&self.aliases)));
        text.push_str(&format!("created: {}\n", self.created));
        if !self.playbook.trim().is_empty() {
            text.push_str(&format!("playbook_by: {}\n", self.playbook_by));
        }
        text.push_str("---\n");
        text.push_str(self.playbook.trim());
        text.push('\n');
        text
    }

    pub fn parse(id: &str, text: &str) -> Result<Scope, String> {
        let (fields, body) = split_front(text)?;
        let name = field(&fields, "name").unwrap_or_default().to_lowercase();
        valid_name(&name)?;
        let description = field(&fields, "description").unwrap_or_default();
        if description.is_empty() {
            return Err("a scope needs a one-line description".to_string());
        }
        Ok(Scope {
            id: id.to_string(),
            name,
            description: description.to_string(),
            parents: parse_list(field(&fields, "parents").unwrap_or_default()),
            aliases: parse_list(field(&fields, "aliases").unwrap_or_default()),
            created: optional(&fields, "created").unwrap_or_default(),
            playbook: body,
            playbook_by: match optional(&fields, "playbook_by").as_deref() {
                Some(BY_AGENT) => BY_AGENT.to_string(),
                _ => BY_USER.to_string(),
            },
        })
    }
}

impl Entry {
    pub fn render(&self) -> String {
        let mut text = String::from("---\n");
        text.push_str(&format!("id: {}\n", self.id));
        text.push_str(&format!("kind: {}\n", self.kind));
        text.push_str(&format!("title: {}\n", one_line(&self.title)));
        text.push_str(&format!("scopes: {}\n", render_list(&self.scopes)));
        text.push_str(&format!("exclude: {}\n", render_list(&self.exclude)));
        text.push_str(&format!("sources: {}\n", render_list(&self.sources)));
        text.push_str(&format!("provenance: {}\n", self.provenance));
        if let Some(date) = &self.verified_at {
            text.push_str(&format!("verified_at: {}\n", date));
        }
        if let Some(date) = &self.review_after {
            text.push_str(&format!("review_after: {}\n", date));
        }
        text.push_str(&format!("created: {}\n", self.created));
        text.push_str(&format!("updated: {}\n", self.updated));
        text.push_str("---\n");
        text.push_str(self.body.trim());
        text.push('\n');
        text
    }

    pub fn parse(id: &str, text: &str) -> Result<Entry, String> {
        let (fields, body) = split_front(text)?;
        if let Some(written) = optional(&fields, "id")
            && written != id
        {
            return Err(format!(
                "the file is named {} but its id says {}",
                id, written
            ));
        }
        let title = field(&fields, "title").unwrap_or_default();
        if title.is_empty() {
            return Err("an entry needs a title".to_string());
        }
        let provenance = optional(&fields, "provenance").unwrap_or_else(|| "user".to_string());
        if !PROVENANCES.contains(&provenance.as_str()) {
            return Err(format!(
                "provenance '{}' is not one of {}",
                provenance,
                PROVENANCES.join(", ")
            ));
        }
        let created = optional(&fields, "created").unwrap_or_default();
        Ok(Entry {
            id: id.to_string(),
            kind: optional(&fields, "kind")
                .unwrap_or_else(|| DEFAULT_KIND.to_string())
                .to_lowercase(),
            title: title.to_string(),
            scopes: parse_list(field(&fields, "scopes").unwrap_or_default()),
            exclude: parse_list(field(&fields, "exclude").unwrap_or_default()),
            sources: parse_list(field(&fields, "sources").unwrap_or_default()),
            provenance,
            verified_at: optional(&fields, "verified_at"),
            review_after: optional(&fields, "review_after"),
            updated: optional(&fields, "updated").unwrap_or_else(|| created.clone()),
            created,
            body,
        })
    }
}
