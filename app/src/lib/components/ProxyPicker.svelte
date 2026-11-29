<script lang="ts">
  import { t } from "../i18n";
  import { onMount } from "svelte";
  import { api, PROXY_DIRECT, type ProxyPick, type ProxyScheme, type Settings } from "../api";

  /**
   * The proxy a download goes through: the way the settings say ("Default"), none, or one
   * of the saved proxies. Hidden until a proxy is saved (Settings → Network).
   */
  let {
    value = $bindable(),
    url = "",
    disabled = false,
    label = true,
    onchange,
  }: {
    value: ProxyPick;
    /** The address it is for: a proxy chosen for its site shows as the default. */
    url?: string;
    disabled?: boolean;
    /** Show "Proxy" beside it. */
    label?: boolean;
    /** Called with the pick when the user changes it. */
    onchange?: (pick: ProxyPick) => void;
  } = $props();

  let settings = $state<Settings | null>(null);
  let summary = $state("");
  onMount(async () => {
    settings = await api.getSettings().catch(() => null);
    summary = await api.proxyStatus().then((r) => r.summary, () => "");
  });

  const proxies = $derived(settings?.proxy.proxies ?? []);

  const schemeName: Record<ProxyScheme, string> = {
    http: "settings-http",
    https: "settings-https",
    socks4: "settings-socks4",
    socks4a: "settings-socks4a",
    socks5: "settings-socks5",
  };

  function nameOf(pick: string): string {
    return pick === PROXY_DIRECT
      ? t("settings-no-proxy")
      : (proxies.find((p) => p.id === pick)?.name ?? pick);
  }

  /** What the most specific site rule that names a proxy says for this address. */
  const siteRule = $derived.by(() => {
    let host = "";
    try {
      host = new URL(url).hostname.toLowerCase().replace(/\.$/, "").replace(/^www\./, "");
    } catch {
      return null;
    }
    const rules = (settings?.server_limits ?? [])
      .filter((l) => l.proxy && (host === l.host || host.endsWith(`.${l.host}`)))
      .sort((a, b) => b.host.length - a.host.length);
    return rules[0]?.proxy ?? null;
  });

  const defaultLabel = $derived(
    siteRule
      ? t("proxy-picker-default-site", { proxy: nameOf(siteRule) })
      : t("proxy-picker-default", { proxy: summary || t("settings-no-proxy") }),
  );
</script>

{#if proxies.length > 0 || value}
  <label class="proxy" title={t("proxy-picker-the-proxy-these-downloads-go-through")}>
    {#if label}<span class="hint">{t("proxy-picker-proxy")}</span>{/if}
    <select
      class="input"
      {disabled}
      value={value ?? ""}
      onchange={(e) => {
        value = e.currentTarget.value || null;
        onchange?.(value);
      }}
    >
      <option value="">{defaultLabel}</option>
      <option value={PROXY_DIRECT}>{t("settings-no-proxy")}</option>
      {#each proxies as p (p.id)}
        <option value={p.id}>{p.name} · {t(schemeName[p.scheme])} {p.host}:{p.port}</option>
      {/each}
      {#if value && value !== PROXY_DIRECT && !proxies.some((p) => p.id === value)}
        <option value={value}>{value}</option>
      {/if}
    </select>
  </label>
{/if}

<style>
  .proxy {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .proxy select {
    height: 34px;
    flex: 1;
    min-width: 0;
  }
</style>
