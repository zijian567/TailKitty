"use client";

import * as React from "react";

/**
 * Crisp white-outlined black cat head mark mirroring catcursor.space's
 * 48px header logo silhouette, paired with the TailKitty wordmark.
 */
export function TailKittyBrandMark({ compact = false }: { compact?: boolean }) {
  return (
    <span className="inline-flex items-center gap-2.5 select-none">
      <svg
        width="44"
        height="40"
        viewBox="0 0 56 50"
        fill="none"
        aria-hidden="true"
        className="shrink-0"
      >
        {/* Crisp paper-white die-cut sticker contour */}
        <path
          d="M11 22 L9 8 C9 6.2 11.1 5.4 12.4 6.6 L21 14 C25.5 12.8 30.5 12.8 35 14 L43.6 6.6 C44.9 5.4 47 6.2 47 8 L45 22 C46.8 25.5 47.4 29.8 46.2 33.8 C44.4 39.8 37.8 44 28 44 C18.2 44 11.6 39.8 9.8 33.8 C8.6 29.8 9.2 25.5 11 22 Z"
          fill="#f6f6f3"
          stroke="#f6f6f3"
          strokeWidth="6.5"
          strokeLinejoin="round"
        />
        {/* Ink-black cat head */}
        <path
          d="M11 22 L9 8 C9 6.2 11.1 5.4 12.4 6.6 L21 14 C25.5 12.8 30.5 12.8 35 14 L43.6 6.6 C44.9 5.4 47 6.2 47 8 L45 22 C46.8 25.5 47.4 29.8 46.2 33.8 C44.4 39.8 37.8 44 28 44 C18.2 44 11.6 39.8 9.8 33.8 C8.6 29.8 9.2 25.5 11 22 Z"
          fill="#050505"
        />
        {/* Signature amber ring eyes (#e9b53a) */}
        <circle cx="21" cy="27.5" r="5" fill="#e9b53a" />
        <circle cx="21.4" cy="27.5" r="2.7" fill="#050505" />
        <circle cx="19.8" cy="26" r="1.05" fill="#f6f6f3" />
        <circle cx="35" cy="27.5" r="5" fill="#e9b53a" />
        <circle cx="35.4" cy="27.5" r="2.7" fill="#050505" />
        <circle cx="33.8" cy="26" r="1.05" fill="#f6f6f3" />
      </svg>
      {!compact && (
        <span className="text-[21px] font-bold tracking-[-0.03em] text-[#050505]">
          TailKitty
        </span>
      )}
    </span>
  );
}

/**
 * Tilted torn-paper amber masking tape + gently swaying sticker-outlined
 * bell & three-feather cat toy anchored to the top-right corner of the Hero card.
 */
export function TapeAndToyBadge({ label }: { label: string }) {
  return (
    <div
      aria-hidden="true"
      className="pointer-events-none absolute -top-5 -right-5 z-20 hidden sm:block select-none"
    >
      {/* Tilted masking tape strip */}
      <div className="ct-tape-shadow relative rotate-[22deg]">
        <svg
          width="174"
          height="38"
          viewBox="0 0 174 38"
          fill="none"
          className="block"
        >
          <path
            d="M4 3 L169 2 L166 10 L171 19 L167 28 L170 35 L3 36 L6 27 L2 18 L6 10 Z"
            fill="#e9b53a"
            fillOpacity="0.93"
          />
          <path
            d="M12 6 L160 5"
            stroke="#f6f6f3"
            strokeOpacity="0.28"
            strokeWidth="1.5"
          />
        </svg>
        <span className="absolute inset-0 flex items-center justify-center text-[13px] font-bold tracking-[-0.01em] text-[#050505]">
          {label}
        </span>
      </div>

      {/* Dangling cord + gold bell + 3 feathers with crisp white sticker contour */}
      <div className="ct-toy-sway relative -mt-1 ml-[104px] w-[58px]">
        <svg width="58" height="106" viewBox="0 0 58 106" fill="none">
          {/* Hanging cord */}
          <path
            d="M29 0 C29 12 30 22 29 33"
            stroke="#2a2926"
            strokeWidth="1.8"
            strokeLinecap="round"
          />

          {/* White die-cut sticker backdrop around bell & feathers */}
          <g
            stroke="#f6f6f3"
            strokeWidth="7"
            strokeLinejoin="round"
            strokeLinecap="round"
            fill="#f6f6f3"
          >
            <circle cx="29" cy="40" r="8" />
            <path d="M27 47 C16 54 9 67 11 81 C19 76 26 65 28 50 Z" />
            <path d="M31 47 C42 54 49 67 47 81 C39 76 32 65 30 50 Z" />
            <path d="M29 48 C22 64 22 83 29 96 C36 83 36 64 29 48 Z" />
          </g>

          {/* Left ink-black feather */}
          <g className="ct-feather-left">
            <path
              d="M27 47 C16 54 9 67 11 81 C19 76 26 65 28 50 Z"
              fill="#19191c"
            />
            <path
              d="M26 50 L14 75"
              stroke="#f6f6f3"
              strokeOpacity="0.45"
              strokeWidth="1.1"
              strokeLinecap="round"
            />
          </g>

          {/* Right warm amber feather */}
          <g className="ct-feather-right">
            <path
              d="M31 47 C42 54 49 67 47 81 C39 76 32 65 30 50 Z"
              fill="#e9b53a"
            />
            <path
              d="M32 50 L44 75"
              stroke="#f6f6f3"
              strokeOpacity="0.6"
              strokeWidth="1.1"
              strokeLinecap="round"
            />
          </g>

          {/* Center terracotta feather */}
          <path
            d="M29 48 C22 64 22 83 29 96 C36 83 36 64 29 48 Z"
            fill="#d8573d"
          />
          <path
            d="M29 52 L29 90"
            stroke="#f3a58f"
            strokeWidth="1.2"
            strokeLinecap="round"
          />

          {/* Gold bell */}
          <circle cx="29" cy="40" r="7.5" fill="#e9b53a" stroke="#050505" strokeWidth="1.5" />
          <path d="M22.5 41.5 H35.5" stroke="#050505" strokeWidth="1.4" />
          <circle cx="29" cy="44" r="1.6" fill="#050505" />
          <circle cx="26.5" cy="37.2" r="1.5" fill="#f6f6f3" fillOpacity="0.7" />
        </svg>
      </div>
    </div>
  );
}

/** Small amber paw print icon used for Hero bullet rows */
export function AmberPawIcon({ className = "h-5 w-5" }: { className?: string }) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="#e9b53a"
      aria-hidden="true"
      className={`shrink-0 ${className}`}
    >
      <circle cx="7.5" cy="8.5" r="2.1" />
      <circle cx="12" cy="6.6" r="2.1" />
      <circle cx="16.5" cy="8.5" r="2.1" />
      <circle cx="19" cy="12.6" r="1.8" />
      <path d="M12 11.2 C8.8 11.2 6.5 13.8 6.8 16.5 C7 18.4 8.7 19.4 10.6 18.9 C11.5 18.6 12.5 18.6 13.4 18.9 C15.3 19.4 17 18.4 17.2 16.5 C17.5 13.8 15.2 11.2 12 11.2 Z" />
    </svg>
  );
}

/** Rolling warm-amber yarn ball SVG matching the real Playground 3D yarn ball */
export function AmberYarnIcon({ size = 44 }: { size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 64 56"
      fill="none"
      aria-hidden="true"
      className="shrink-0"
    >
      {/* Trailing white-bordered yarn tail */}
      <path
        d="M40 39 C47 43 53 40 60 42"
        stroke="#f6f6f3"
        strokeWidth="6.2"
        strokeLinecap="round"
      />
      <path
        d="M40 39 C47 43 53 40 60 42"
        stroke="#e9b53a"
        strokeWidth="2.6"
        strokeLinecap="round"
      />
      {/* Crisp sticker paper halo */}
      <circle cx="26" cy="28" r="22.5" fill="#f6f6f3" />
      <circle cx="26" cy="28" r="18.5" fill="#e9b53a" />
      <path
        d="M12 20 C19 15 33 16 41 23 M10 29 C18 24 33 25 43 31 M13 37 C21 33 32 34 39 38"
        stroke="#f8d57e"
        strokeWidth="2.2"
        strokeLinecap="round"
      />
      <path
        d="M18 12 C22 21 23 34 18 44 M29 10 C33 20 33 34 28 45"
        stroke="#b57d14"
        strokeWidth="1.9"
        strokeLinecap="round"
      />
    </svg>
  );
}

export function AppleLogo({ className = "h-4.5 w-4.5" }: { className?: string }) {
  return (
    <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true" className={className}>
      <path d="M16.365 1.43c0 1.14-.493 2.27-1.177 3.08-.744.9-1.99 1.57-2.987 1.57-.12 0-.23-.02-.3-.03-.01-.06-.04-.22-.04-.39 0-1.15.572-2.27 1.206-2.98.804-.94 2.142-1.64 3.248-1.68.03.13.05.28.05.43zm4.565 15.71c-.03.07-.463 1.58-1.518 3.12-.945 1.34-1.94 2.71-3.43 2.71-1.517 0-1.9-.88-3.63-.88-1.698 0-2.302.91-3.67.91-1.377 0-2.332-1.26-3.428-2.8-1.287-1.82-2.323-4.63-2.323-7.28 0-4.28 2.797-6.55 5.552-6.55 1.448 0 2.675.95 3.6.95.865 0 2.222-1.01 3.902-1.01.613 0 2.886.06 4.374 2.19-.13.09-2.383 1.37-2.383 4.19 0 3.26 2.854 4.42 2.955 4.45z" />
    </svg>
  );
}

export function WindowsLogo({ className = "h-4 w-4" }: { className?: string }) {
  return (
    <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true" className={className}>
      <path d="M3 3h8.5v8.5H3V3zm9.5 0H21v8.5h-8.5V3zM3 12.5h8.5V21H3v-8.5zm9.5 0H21V21h-8.5v-8.5z" />
    </svg>
  );
}

export function GitHubLogo({ className = "h-5 w-5" }: { className?: string }) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="currentColor"
      aria-hidden="true"
      className={`shrink-0 ${className}`}
    >
      <path
        fillRule="evenodd"
        clipRule="evenodd"
        d="M12 2C6.477 2 2 6.484 2 12.017c0 4.425 2.865 8.18 6.839 9.504.5.092.682-.217.682-.483 0-.237-.008-.868-.013-1.703-2.782.605-3.369-1.343-3.369-1.343-.454-1.158-1.11-1.466-1.11-1.466-.908-.62.069-.608.069-.608 1.003.07 1.53 1.032 1.53 1.032.892 1.53 2.341 1.088 2.91.832.092-.647.35-1.088.636-1.338-2.22-.253-4.555-1.113-4.555-4.951 0-1.093.39-1.988 1.029-2.688-.103-.253-.446-1.272.098-2.65 0 0 .84-.27 2.75 1.026A9.564 9.564 0 0112 6.844c.85.004 1.705.115 2.504.337 1.909-1.296 2.747-1.027 2.747-1.027.546 1.379.202 2.398.1 2.651.64.7 1.028 1.595 1.028 2.688 0 3.848-2.339 4.695-4.566 4.943.359.309.678.92.678 1.855 0 1.338-.012 2.419-.012 2.747 0 .268.18.58.688.482A10.019 10.019 0 0022 12.017C22 6.484 17.522 2 12 2z"
      />
    </svg>
  );
}
