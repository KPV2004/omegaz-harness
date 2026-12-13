/**
 * A mod's own UI panel. Mods are third-party code, and the app runs with no CSP
 * (`tauri.conf.json` → `"csp": null`), so the panel gets its own policy: inline scripts
 * and styles only, no network (fetch, XHR, WebSocket, remote scripts/images/fonts), no
 * frames. `sandbox="allow-scripts"` without `allow-same-origin` keeps it off the app's
 * origin, its storage and its DOM; no `allow-forms`/`allow-popups`/`allow-top-navigation`.
 *
 * If the mod ships its own CSP meta tag, the browser enforces both, so a mod can only
 * tighten this policy, never loosen it.
 */
export const MOD_PANEL_CSP =
  "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:";

const CSP_META = `<meta http-equiv="Content-Security-Policy" content="${MOD_PANEL_CSP}">`;

/**
 * Puts the CSP meta tag first, before any mod markup (only a leading doctype stays in
 * front, to keep standards mode). As the first element, the parser places it in the
 * implied <head>, where CSP is honoured, whatever the mod's HTML looks like. Searching for
 * the mod's own `<head>` instead could be dodged with a fake one inside a comment.
 */
export function withPanelCsp(html: string): string {
  const doctype = /^\s*<!doctype[^>]*>/i.exec(html);
  const at = doctype ? doctype[0].length : 0;
  return html.slice(0, at) + CSP_META + html.slice(at);
}

export function ModPanelFrame({ title, html }: { title: string; html: string }) {
  return (
    <iframe
      title={title}
      srcDoc={withPanelCsp(html)}
      sandbox="allow-scripts"
      referrerPolicy="no-referrer"
      className="mod-iframe"
    />
  );
}
