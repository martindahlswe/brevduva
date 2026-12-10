/** Common provider presets to prefill the setup form. (Its own module without zod, so the web app can import it without the validators.) */
export const presets: Record<string, { imap: [string, number]; smtp: [string, number] }> = {
  "Gmail (app password)": { imap: ["imap.gmail.com", 993], smtp: ["smtp.gmail.com", 465] },
  "Fastmail": { imap: ["imap.fastmail.com", 993], smtp: ["smtp.fastmail.com", 465] },
  "Outlook / Microsoft 365": { imap: ["outlook.office365.com", 993], smtp: ["smtp.office365.com", 587] },
  "iCloud": { imap: ["imap.mail.me.com", 993], smtp: ["smtp.mail.me.com", 587] },
};
