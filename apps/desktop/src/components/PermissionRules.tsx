import { useCallback, useEffect, useState } from "react";
import { formatIpcError, listPermissionRules, removePermissionRule } from "../ipc";
import type { PermissionRule } from "../types";
import { Icon } from "./Icon";

/** Settings → Permissions: the "Always allow" rules saved for each profile. */
export function PermissionRules({ isTauri, profiles }: { isTauri: boolean; profiles: string[] }) {
  const [profile, setProfile] = useState(profiles[0] ?? "");
  const [rules, setRules] = useState<PermissionRule[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    if (!profile && profiles[0]) setProfile(profiles[0]);
  }, [profile, profiles]);

  const load = useCallback(async () => {
    if (!isTauri || !profile) return;
    setLoading(true);
    try {
      setRules(await listPermissionRules(profile));
      setError(null);
    } catch (err) {
      setError(formatIpcError(err));
    } finally {
      setLoading(false);
    }
  }, [isTauri, profile]);

  useEffect(() => {
    void load();
  }, [load]);

  const remove = async (rule: PermissionRule) => {
    try {
      await removePermissionRule(profile, rule);
      await load();
    } catch (err) {
      setError(formatIpcError(err));
    }
  };

  return (
    <section className="card">
      <div className="card-header">
        <div>
          <h3 className="card-title">Always-allowed actions</h3>
          <p className="card-desc">
            When a CLI agent (Claude Code, Antigravity, Gemini CLI, OpenCode) wants to write a file or run a command, omegaZ asks
            first. Choosing <strong>Always allow</strong> saves a rule here so it won't ask
            again for this profile. Commands are matched by their first two words, and
            chained commands (<code>&amp;&amp;</code>, <code>|</code>, <code>;</code>) always ask.
          </p>
        </div>
        <select
          className="pu-select"
          value={profile}
          onChange={(e) => setProfile(e.target.value)}
          aria-label="Profile"
        >
          {profiles.map((p) => (
            <option key={p} value={p}>
              {p}
            </option>
          ))}
        </select>
      </div>

      {error && (
        <div className="pu-error" role="alert">
          {error}
        </div>
      )}

      {!isTauri ? (
        <div className="git-empty">Needs the omegaZ desktop app.</div>
      ) : rules.length === 0 ? (
        <div className="git-empty">
          {loading ? "Loading…" : `No saved rules for ${profile || "this profile"}. Every action asks first.`}
        </div>
      ) : (
        <ul className="perm-rules">
          {rules.map((r) => (
            <li key={`${r.tool}:${r.command_prefix ?? ""}`}>
              <Icon name="shield" size={13} />
              <span className="perm-rule-tool">{r.tool}</span>
              {r.command_prefix ? (
                <code>{r.command_prefix} …</code>
              ) : (
                <span className="perm-muted">any target</span>
              )}
              <button
                type="button"
                className="icon-btn"
                onClick={() => void remove(r)}
                aria-label={`Remove rule ${r.tool} ${r.command_prefix ?? ""}`}
                title="Remove: ask again next time"
              >
                <Icon name="trash" size={13} />
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
