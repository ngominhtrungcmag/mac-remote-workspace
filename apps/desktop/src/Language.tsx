import {
  createContext,
  useContext,
  useEffect,
  useState,
  type ReactNode,
} from "react";
import vietnamese from "./translations.vi.json";

type Language = "en" | "vi";
const translations: Readonly<Record<string, string>> = vietnamese;
const LanguageContext = createContext<{
  language: Language;
  setLanguage: (language: Language) => void;
  t: (text: string) => string;
}>({
  language: "en",
  setLanguage: () => {},
  t: (text: string) => text,
});

export function LanguageProvider({ children }: { children: ReactNode }) {
  const [language, updateLanguage] = useState<Language>(() => {
    if (typeof window === "undefined") return "en";
    try {
      return window.localStorage.getItem("mrw.language") === "vi" ? "vi" : "en";
    } catch {
      return "en";
    }
  });
  useEffect(() => {
    document.documentElement.lang = language;
  }, [language]);
  function setLanguage(next: Language) {
    updateLanguage(next);
    try {
      window.localStorage.setItem("mrw.language", next);
    } catch {
      // The current session can still change language when storage is unavailable.
    }
  }
  const t = (text: string) =>
    language === "vi" ? (translations[text] ?? text) : text;
  return (
    <LanguageContext.Provider value={{ language, setLanguage, t }}>
      {children}
    </LanguageContext.Provider>
  );
}

export function useLanguage() {
  return useContext(LanguageContext);
}
