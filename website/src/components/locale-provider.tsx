"use client";

import * as React from "react";
import { usePathname } from "next/navigation";
import type { Locale } from "@/lib/tailkitty-data";

interface LocaleContextValue {
  locale: Locale;
  setLocale: React.Dispatch<React.SetStateAction<Locale>>;
  toggleLocale: () => void;
}

const LocaleContext = React.createContext<LocaleContextValue | null>(null);

const STORAGE_KEY = "tailkitty-locale";

export function LocaleProvider({ children }: { children: React.ReactNode }) {
  const [locale, setLocale] = React.useState<Locale>("zh");
  const pathname = usePathname();

  React.useEffect(() => {
    try {
      const saved = window.localStorage.getItem(STORAGE_KEY);
      if (saved === "en" || saved === "zh") {
        setLocale(saved);
      }
    } catch {
      // ignore storage restrictions
    }
  }, []);

  React.useEffect(() => {
    document.documentElement.lang = locale === "zh" ? "zh-CN" : "en";
    try {
      window.localStorage.setItem(STORAGE_KEY, locale);
    } catch {
      // ignore
    }

    const isPlayground = pathname?.startsWith("/playground");
    if (isPlayground) {
      document.title =
        locale === "zh"
          ? "TailKitty 互动沙盒与骨骼帧表 — 纯 Rust 桌面鼠标宠物"
          : "TailKitty Playground & Sprite Sheet — Pure Rust Desktop Companion";
    } else {
      document.title =
        locale === "zh"
          ? "TailKitty — 给你的鼠标一点喵格 | 纯 Rust 原生桌面宠物"
          : "TailKitty — Give your cursor a purrsonality | Pure Rust Desktop Pet";
    }
  }, [locale, pathname]);

  const toggleLocale = React.useCallback(() => {
    setLocale((prev) => (prev === "zh" ? "en" : "zh"));
  }, []);

  return (
    <LocaleContext.Provider value={{ locale, setLocale, toggleLocale }}>
      {children}
    </LocaleContext.Provider>
  );
}

export function useLocale() {
  const ctx = React.useContext(LocaleContext);
  if (!ctx) {
    return {
      locale: "zh" as Locale,
      setLocale: () => {},
      toggleLocale: () => {},
    };
  }
  return ctx;
}
