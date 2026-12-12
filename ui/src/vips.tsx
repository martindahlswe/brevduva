import { useEffect, useState } from "react";
import { fmtNumber, t } from "./i18n.ts";
import { api, type Folder } from "./api.ts";
import { Icon } from "./icons.tsx";
import type { MenuItem } from "./ui.tsx";

/**
 * VIPs: the people whose mail matters most. Kept by the app by address, the same for every account (a star on a
 * contact makes each of its addresses a VIP). Their mail has a smart folder of its own ("vip": every account's mail
 * from them, newest first), is always Important in the split inbox, and can be the only mail announced, or the only
 * mail that gets through quiet hours (Settings > Notifications and privacy). Read once and shared here.
 */
export interface Vip { address: string; name: string }
export interface VipView { vips: Vip[]; total: number; unseen: number }

/** The VIP smart folder's id, as the folder list and the message list know it. */
export const VIP_FOLDER = "vip";

let view: VipView | null = null;
const subs = new Set<(v: VipView) => void>();
const tell = (v: VipView) => { view = v; subs.forEach((f) => f(v)); };
let loading: Promise<VipView> | null = null;

/** Reads the VIPs and their smart folder's counts again. */
export function reloadVips(): Promise<VipView> {
  loading ??= api<VipView>("/vips").then((v) => { tell(v); return v; }).finally(() => { loading = null; });
  return loading;
}

/** The VIPs and their mail's counts (null until known), read again when mail changes. */
export function useVips(): VipView | null {
  const [v, setV] = useState<VipView | null>(view);
  useEffect(() => {
    subs.add(setV);
    if (!view) reloadVips().catch(() => {});
    const again = () => { reloadVips().catch(() => {}); };
    const events = ["brevduva:refresh", "brevduva:bulkmoved", "brevduva:moved"];
    events.forEach((e) => window.addEventListener(e, again));
    const timer = setInterval(again, 60_000);
    return () => { subs.delete(setV); events.forEach((e) => window.removeEventListener(e, again)); clearInterval(timer); };
  }, []);
  return v;
}

export const isVip = (v: VipView | null, address: string) => !!v?.vips.some((x) => x.address === address.trim().toLowerCase());

/** Makes the addresses VIPs (`name`: as shown in the list of VIPs). */
export const addVips = (addresses: string[], name = "") =>
  api<VipView>("/vips", { method: "POST", body: JSON.stringify({ addresses, name }) }).then((v) => { tell(v); return v; });

/** No longer VIPs. */
export async function removeVips(addresses: string[]): Promise<VipView> {
  let v: VipView | null = null;
  for (const a of addresses) v = await api<VipView>(`/vips/${encodeURIComponent(a.trim().toLowerCase())}`, { method: "DELETE" });
  if (v) tell(v);
  return v ?? await reloadVips();
}

/** "Add to VIPs" / "Remove from VIPs" for a person in a right-click menu; `say` tells how it went (a toast). */
export function vipMenuItem(v: VipView | null, p: { name: string; address: string }, say: (message: string, error?: boolean) => void): MenuItem {
  const who = p.name || p.address;
  return isVip(v, p.address)
    ? { label: t("Remove from VIPs"), icon: "star", onClick: () => { removeVips([p.address]).then(() => say(t("{who} is no longer a VIP", { who })), (e) => say(e.message, true)); } }
    : { label: t("Add to VIPs"), icon: "star", onClick: () => { addVips([p.address], p.name).then(() => say(t("{who} is a VIP: their mail is in VIPs", { who })), (e) => say(e.message, true)); } };
}

/** The VIP smart folder as the message list sees a folder (it lists like All inboxes). */
export const vipFolder = (accountId: string, v: VipView | null): Folder => ({
  id: VIP_FOLDER, accountId, path: "", delimiter: null, name: t("VIPs"), specialUse: null, selectable: true, syncing: false, syncError: null,
  total: v?.total ?? 0, unseen: v?.unseen ?? 0,
});

/** The VIP smart folder in the sidebar, once there are VIPs. */
export function VipNavItem({ active, onSelect }: { active: boolean; onSelect: (id: string) => void }) {
  const v = useVips();
  if (!v?.vips.length) return null;
  return (
    <div className="nav-row">
      <button className="twisty" tabIndex={-1} aria-hidden style={{ visibility: "hidden" }} />
      <button className={`nav-item${active ? " active" : ""}`} aria-current={active ? "true" : undefined} title={t("Mail from your VIPs, in every account")}
        style={{ flex: 1, minWidth: 0 }} onClick={() => onSelect(VIP_FOLDER)}>
        <Icon name="star" size={16} /><span className="nav-name">{t("VIPs")}</span>{v.unseen > 0 && <span className="nav-count">{fmtNumber(v.unseen)}</span>}
      </button>
    </div>
  );
}
