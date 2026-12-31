//! The user's templates: a text, with or without a subject, to put in a message they write.

use rusqlite::{OptionalExtension, params};

use crate::{Result, Store};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    pub name: String,
    /// Empty for none.
    pub subject: String,
    pub text: String,
    /// `text` with its looks; empty for plain text.
    pub html: String,
}

impl Store {
    /// Every template with its id, by name.
    pub fn templates(&self) -> Result<Vec<(u64, Template)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, name, subject, body, html FROM templates ORDER BY name COLLATE NOCASE, id",
        )?;
        let templates = stmt.query_map([], |row| {
            let template = Template {
                name: row.get(1)?,
                subject: row.get(2)?,
                text: row.get(3)?,
                html: row.get(4)?,
            };
            Ok((row.get(0)?, template))
        })?;
        Ok(templates.collect::<rusqlite::Result<_>>()?)
    }

    /// Keeps `template` in place of the one called `id`, or as a new one, and gives its id: `None` when the one
    /// to replace was deleted.
    pub fn save_template(&mut self, id: Option<u64>, template: &Template) -> Result<Option<u64>> {
        let sql = match id {
            Some(_) => {
                "UPDATE templates SET name = ?2, subject = ?3, body = ?4, html = ?5 WHERE id = ?1 RETURNING id"
            }
            None => {
                "INSERT INTO templates (id, name, subject, body, html) VALUES (?1, ?2, ?3, ?4, ?5) RETURNING id"
            }
        };
        let Template {
            name,
            subject,
            text,
            html,
        } = template;
        let kept = self
            .conn
            .query_row(sql, params![id, name, subject, text, html], |row| row.get(0));
        Ok(kept.optional()?)
    }

    pub fn delete_template(&mut self, id: u64) -> Result<()> {
        self.conn.execute("DELETE FROM templates WHERE id = ?1", [id])?;
        Ok(())
    }
}
