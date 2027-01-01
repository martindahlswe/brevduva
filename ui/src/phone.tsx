import { createContext, useContext, useEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Icon } from "./icons.tsx";
import { IconButton, useMedia, type MenuItem } from "./ui.tsx";
import { useContextMenu } from "./ContextMenu.tsx";
import { t } from "./i18n.ts";

/**
 * The phone layout: the same app in a window as narrow as a phone (phone.css has its looks). The header becomes a title
 * bar that each view fills (PhoneBar), Mail, Calendar, Contacts and Tasks are tabs at the bottom (App.tsx), and an open
 * message has its actions there instead (PhoneActions). A wider window never sees any of this.
 */
export const PHONE = "(max-width: 560px)";
export const usePhone = () => useMedia(PHONE);

/** The app's frame, as the views use it: where the title bar's content goes (null in a wider window), and whether the search field is open over it. */
export interface PhoneShell { bar: HTMLElement | null; searching: boolean; setSearching: (on: boolean) => void }
const ShellCtx = createContext<PhoneShell>({ bar: null, searching: false, setSearching: () => {} });
export const PhoneShellProvider = ShellCtx.Provider;

/** Opens a view's own search field over the title bar. Closed, it is cleared: what is hidden must not go on filtering the list. */
export function usePhoneSearch(clear: () => void): () => void {
  const { bar, searching, setSearching } = useContext(ShellCtx);
  const was = useRef(false);
  useEffect(() => { if (was.current && !searching && bar) clear(); was.current = searching; }, [searching]); // eslint-disable-line react-hooks/exhaustive-deps
  return () => setSearching(true);
}

/** A button with a menu that stays on the screen wherever the button is, with room for choices inside choices. */
export function PhoneMenu({ items, label = t("More"), className = "", text }: { items: MenuItem[]; label?: string; className?: string; /** the words under the icon, in the bottom row */ text?: string }) {
  const menu = useContextMenu();
  return (
    <button type="button" className={text ? className : `btn sm ghost icon ${className}`} aria-haspopup="menu" aria-label={text ? undefined : label} title={text ? undefined : label} onClick={(e) => {
      const r = e.currentTarget.getBoundingClientRect();
      menu({ clientX: r.right, clientY: r.bottom + 4, preventDefault() {} }, items);
    }}><Icon name="moreVertical" size={20} />{text}</button>
  );
}

/** What a view puts in the title bar: back (in place of the menu button), its title, its icons, and the rest under More. */
export function PhoneBar({ title, note, onBack, search, children, menu }: {
  title: string; /** a word after the title, such as "offline" */ note?: string; onBack?: () => void; /** a search button that opens the view's field */ search?: boolean; children?: ReactNode; menu?: MenuItem[];
}) {
  const { bar, setSearching } = useContext(ShellCtx);
  if (!bar) return null;
  return createPortal(
    <>
      {onBack && <IconButton icon="chevronLeft" size={20} label={t("Back")} className="phone-back" onClick={onBack} />}
      <h1 className="phone-title">{title}{note && <span className="phone-note"> · {note}</span>}</h1>
      {children}
      {search && <IconButton icon="search" size={20} label={t("Search")} onClick={() => setSearching(true)} />}
      {!!menu?.length && <PhoneMenu items={menu} />}
    </>, bar);
}

/** An open message's actions, at the bottom where the tabs are otherwise. */
export function PhoneActions({ actions, more }: { actions: (MenuItem | false | undefined | null)[]; more: MenuItem[] }) {
  return createPortal(
    <div className="phone-acts" role="toolbar" aria-label={t("Message actions")}>
      {actions.map((a) => a && <button key={a.label} type="button" className={a.danger ? "danger" : ""} disabled={a.disabled} onClick={a.onClick}>{a.icon && <Icon name={a.icon} size={20} />}<span>{a.label}</span></button>)}
      <PhoneMenu items={more} text={t("More")} />
    </div>, document.body);
}
