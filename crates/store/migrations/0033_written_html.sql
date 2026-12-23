-- HTML an agent wrote for a draft, sanitised (#417); empty for drafts written as text or Markdown.
ALTER TABLE drafts ADD COLUMN written_html TEXT NOT NULL DEFAULT '';
