// Applies the persisted light / dark preference before first paint.
// Kept as an external file (not an inline <script>) so the CSP can use `script-src 'self'`.
try {
  document.querySelector('meta[name="color-scheme"]').content =
    localStorage.getItem("color-scheme") ?? "light dark";
} catch (_) {}
