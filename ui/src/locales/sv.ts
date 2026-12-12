import type { Catalogue } from "../i18n.ts";
import common from "./sv/common.ts";
import app from "./sv/app.ts";
import mail from "./sv/mail.ts";
import reader from "./sv/reader.ts";
import compose from "./sv/compose.ts";
import calendar from "./sv/calendar.ts";
import people from "./sv/people.ts";
import settings from "./sv/settings.ts";
import smart from "./sv/smart.ts";

/**
 * Brevduva in Swedish: each English text the app shows (the key, as the code writes it) and its Swedish. One file per part
 * of the app (sv/*.ts); a text used in several parts is in common.ts, or in each with the same Swedish (the test says when
 * two parts disagree). Plurals: the key is the English `other` form, the entry has both Swedish forms.
 *
 * The words, so the app says one thing one way (as Swedish mail apps do; "du", never "ni"):
 *   Inbox Inkorg · Sent Skickat · Drafts Utkast · Archive (folder) Arkiv, (verb) Arkivera · Junk/Spam Skräppost ·
 *   Trash Papperskorg · Outbox Utkorg · Scheduled Schemalagt · Snooze Snooza (snoozad) · All inboxes Alla inkorgar
 *   message meddelande · mail (the thing) e-post, (the view) E-post · New message Nytt meddelande · Write Skriv ·
 *   conversation konversation · Reply Svara · Reply all Svara alla · Forward Vidarebefordra · Send Skicka ·
 *   Delete (mail, events) Radera · Remove (from a list, an account) Ta bort · Move to Flytta till · Copy to Kopiera till ·
 *   Star Stjärnmärk, starred stjärnmärkt · Mark as read/unread Markera som läst/oläst · Mute Tysta · Label Etikett ·
 *   folder mapp · Smart folders Smarta mappar · Saved search Sparad sökning · Undo Ångra · Search Sök ·
 *   Report spam Rapportera som skräppost · Not spam Inte skräppost · Unsubscribe Avsluta prenumeration ·
 *   Read receipt Läskvitto · attachment bilaga · recipient mottagare · Subject Ämne · From Från · To Till · Cc Kopia ·
 *   Bcc Dold kopia · signature signatur · identity identitet · template mall · draft utkast · filter filter (regel) ·
 *   Reading pane Läsfönster · Command palette Kommandopalett · shortcut kortkommando · Settings Inställningar ·
 *   account konto · sync synkronisera, synkning · notification notis · reminder påminnelse · follow-up uppföljning ·
 *   Calendar Kalender · event händelse · Agenda Agenda · Today Idag · Yesterday Igår · Tomorrow Imorgon ·
 *   invitation inbjudan · Accept Tacka ja · Decline Tacka nej · Maybe/Tentative Kanske · free/busy ledig/upptagen ·
 *   Contacts Kontakter · contact kontakt · address book adressbok · Tasks Uppgifter · task uppgift · due förfaller ·
 *   encryption kryptering · encrypted krypterad · sign signera · key nyckel · certificate certifikat ·
 *   Screener (split inbox) Granskning · Important Viktigt · Newsletters Nyhetsbrev · Notifications Aviseringar ·
 *   Cancel Avbryt · Save Spara · Close Stäng · Done Klar · Edit Redigera · Add Lägg till · Try again Försök igen ·
 *   Back Tillbaka · Open Öppna · Change Ändra · Show Visa · Hide Dölj · Theme Tema · Appearance Utseende
 * Names stay as they are: Brevduva, Nextcloud, Nextcloud Talk, IMAP, SMTP, CalDAV, CardDAV, PGP, S/MIME, Sieve.
 */
const sv: Catalogue = { ...common, ...app, ...mail, ...reader, ...compose, ...calendar, ...people, ...settings, ...smart };
export default sv;
/** Each part's catalogue, for the test that finds two parts translating one text differently. */
export const parts: Record<string, Catalogue> = { common, app, mail, reader, compose, calendar, people, settings, smart };
