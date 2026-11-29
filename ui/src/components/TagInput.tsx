import { useEffect, useId, useState } from "react";
import { defineMessages, useMessages } from "../i18n";

const messages = defineMessages({
  en: {
    add: "Add tag",
    remove: (tag: string) => `Remove ${tag}`,
  },
  es: {
    add: "Agregar etiqueta",
    remove: (tag: string) => `Quitar ${tag}`,
  },
});

export type TagInputProps = {
  value: string[];
  onChange: (tags: string[]) => void;
  suggest?: (prefix: string) => Promise<string[]>;
  maxCount?: number;
  label?: string;
};

export function TagInput({ value, onChange, suggest, maxCount = Infinity,
  label }: TagInputProps) {
  const t = useMessages(messages);
  const [input, setInput] = useState("");
  const [suggestions, setSuggestions] = useState<string[]>([]);
  const [active, setActive] = useState(-1);
  const listId = useId();

  useEffect(() => {
    if (!suggest || !input.trim()) return;
    let current = true;
    void suggest(input.trim()).then((items) => {
      if (current) { setSuggestions(items); setActive(-1); }
    }, () => { if (current) setSuggestions([]); });
    return () => { current = false; };
  }, [input, suggest]);

  const add = (raw: string) => {
    const tag = raw.trim();
    if (tag && value.length < maxCount &&
      !value.some((existing) => existing.toLocaleLowerCase() === tag.toLocaleLowerCase())) {
      onChange([...value, tag]);
    }
    setInput("");
    setSuggestions([]);
    setActive(-1);
  };

  return <div className="tag-input">
    <div className="tag-chips">
      {value.map((tag, index) => <span className="tag-chip" key={`${tag}-${index}`}>
        {tag}<button type="button" aria-label={t.remove(tag)}
          onClick={() => onChange(value.filter((_, item) => item !== index))}>×</button>
      </span>)}
    </div>
    <input type="text" aria-label={label ?? t.add} aria-controls={suggestions.length ? listId : undefined}
      aria-expanded={suggestions.length > 0} role={suggest ? "combobox" : undefined}
      value={input} disabled={value.length >= maxCount}
      onChange={(event) => { setInput(event.target.value); if (!event.target.value.trim()) setSuggestions([]); }}
      onKeyDown={(event) => {
        if (event.key === "ArrowDown" && suggestions.length) {
          event.preventDefault(); setActive((current) => (current + 1) % suggestions.length);
        } else if (event.key === "ArrowUp" && suggestions.length) {
          event.preventDefault(); setActive((current) => current <= 0 ? suggestions.length - 1 : current - 1);
        } else if (event.key === "Enter" || event.key === ",") {
          event.preventDefault(); add(active >= 0 ? (suggestions[active] ?? input) : input);
        } else if (event.key === "Backspace" && !input && value.length) {
          onChange(value.slice(0, -1));
        } else if (event.key === "Escape") {
          setSuggestions([]); setActive(-1);
        }
      }} />
    {suggestions.length > 0 && <ul className="tag-suggestions" id={listId} role="listbox">
      {suggestions.map((item, index) => <li key={`${item}-${index}`} role="option"
        aria-selected={index === active}>
        <button type="button" onMouseDown={(event) => event.preventDefault()}
          onClick={() => add(item)}>{item}</button>
      </li>)}
    </ul>}
  </div>;
}
