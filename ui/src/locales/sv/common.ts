import type { Catalogue } from "../../i18n.ts";

/** Texts used all over the app (buttons, the standard folders, units of time). */
const sv: Catalogue = {
  // the standard folders (api.ts folderName)
  "Inbox": "Inkorg",
  "Sent": "Skickat",
  "Drafts": "Utkast",
  "Archive|folder": "Arkiv",
  "Archive": "Arkivera",
  "Junk": "Skräppost",
  "Trash": "Papperskorg",
  "All inboxes": "Alla inkorgar",
  // sorting and filtering the list (api.ts)
  "Newest first": "Nyast först",
  "Oldest first": "Äldst först",
  "Sender A–Z": "Avsändare A–Ö",
  "Subject A–Z": "Ämne A–Ö",
  "Largest first": "Störst först",
  "All": "Alla",
  "Unread": "Olästa",
  "Starred": "Stjärnmärkta",
  "Attachments": "Bilagor",
  // uploads (api.ts)
  "Upload failed ({status})": "Uppladdningen misslyckades ({status})",
  "Upload failed": "Uppladdningen misslyckades",
  "Upload failed: network error": "Uppladdningen misslyckades: nätverksfel",
  "Upload cancelled": "Uppladdningen avbröts",
  // the language setting
  "Language": "Språk",
  "Automatic ({language})": "Automatiskt ({language})",
  "English": "English",
  "Svenska": "Svenska",
  "The app's menus, buttons and messages. Dates and times follow it too.": "Appens menyer, knappar och meddelanden. Datum och tider följer också språket.",
  // everywhere
  "Cancel": "Avbryt",
  "Save": "Spara",
  "Close": "Stäng",
  "Done": "Klar",
  "OK": "OK",
  "Edit": "Redigera",
  "Add": "Lägg till",
  "Remove": "Ta bort",
  "Delete": "Radera",
  "Undo": "Ångra",
  "Try again": "Försök igen",
  "Back": "Tillbaka",
  "Open": "Öppna",
  "Change": "Ändra",
  "Show": "Visa",
  "Hide": "Dölj",
  "Today": "Idag",
  "Yesterday": "Igår",
  "Tomorrow": "Imorgon",
  "(no subject)": "(inget ämne)",
  "(no title)": "(ingen titel)",
  "{count} messages": { one: "{count} meddelande", other: "{count} meddelanden" },
};
export default sv;
