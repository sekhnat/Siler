<script lang="ts">
  import { t } from "../i18n";
  import { Plus, X } from "@lucide/svelte";
  import type { ProxyScheme, Settings } from "../api";

  /**
   * The saved proxies: what Manual mode can use, and what each download or site can pick.
   * Passwords are typed here and saved to the keyring when Settings is saved; an empty one
   * keeps what is saved.
   */
  let {
    s = $bindable(),
    passwords = $bindable(),
    saved,
    keyring,
  }: {
    s: Settings;
    /** Typed passwords by proxy id. */
    passwords: Record<string, string>;
    /** The proxies that already have a password in the keyring. */
    saved: string[];
    keyring: boolean;
  } = $props();

  const schemes: { key: ProxyScheme; label: () => string }[] = [
    { key: "http", label: () => t("settings-http") },
    { key: "https", label: () => t("settings-https") },
    { key: "socks4", label: () => t("settings-socks4") },
    { key: "socks4a", label: () => t("settings-socks4a") },
    { key: "socks5", label: () => t("settings-socks5") },
  ];

  function add() {
    const id = `p-${Math.random().toString(16).slice(2, 10).padEnd(8, "0")}`;
    s.proxy.proxies = [...s.proxy.proxies, { id, name: "", scheme: "http", host: "", port: 8080, username: "" }];
    if (!s.proxy.manual) s.proxy.manual = id;
  }

  function remove(id: string) {
    s.proxy.proxies = s.proxy.proxies.filter((p) => p.id !== id);
    delete passwords[id];
    if (s.proxy.manual === id) s.proxy.manual = s.proxy.proxies[0]?.id ?? "";
    for (const l of s.server_limits) if (l.proxy === id) l.proxy = null;
  }
</script>

<div class="field">
  <span class="label">{t("proxies-saved")}</span>
  <div class="hint">{t("proxies-saved-hint")}</div>
  {#each s.proxy.proxies as p (p.id)}
    <div class="saved">
      <input class="input" bind:value={p.name} placeholder={t("proxies-name")} spellcheck="false" />
      <select class="input" bind:value={p.scheme} aria-label={t("settings-type")}>
        {#each schemes as sc (sc.key)}<option value={sc.key}>{sc.label()}</option>{/each}
      </select>
      <input class="input" bind:value={p.host} placeholder={t("settings-proxy-example-com")} aria-label={t("settings-address")} spellcheck="false" />
      <input class="input" type="number" min="1" max="65535" bind:value={p.port} aria-label={t("settings-port")} />
      <div class="login">
      <input class="input" bind:value={p.username} placeholder={t("settings-username")} aria-label={t("settings-username")} autocomplete="off" spellcheck="false" />
      <input
        class="input"
        type="password"
        bind:value={passwords[p.id]}
        disabled={!p.username.trim() || !keyring}
        placeholder={!keyring ? t("settings-no-keyring-available") : saved.includes(p.id) ? t("settings-saved-in-the-keyring") : t("settings-password")}
        aria-label={t("settings-password")}
        autocomplete="new-password"
      />
      <button class="icon-btn sm" title={t("settings-remove")} onclick={() => remove(p.id)}><X size={15} /></button>
      </div>
    </div>
  {/each}
  <button class="btn btn-sm add" onclick={add}><Plus size={14} /> {t("proxies-add")}</button>
</div>

<style>
  /* Two lines each: what and where, then the login. */
  .saved {
    display: grid;
    grid-template-columns: 1.3fr 118px 1.6fr 96px;
    gap: 6px;
    align-items: center;
    margin-top: 10px;
    padding: 8px;
    border: 1px solid var(--border, rgba(255, 255, 255, 0.08));
    border-radius: 8px;
  }
  .login {
    grid-column: 1 / -1;
    display: grid;
    grid-template-columns: 1fr 1fr 30px;
    gap: 6px;
    align-items: center;
  }
  .add {
    margin-top: 8px;
  }
</style>
