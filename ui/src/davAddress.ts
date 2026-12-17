/**
 * The address a refusal offers instead (in English or Swedish): the server's DNS records or its /.well-known/ address
 * send calendar and contacts requests to another server, which is used only when the user says so.
 */
export function otherServer(message: string): string | null {
  const m = /(?:enter|Ange) (https?:\/\/\S+) (?:as the server address|som serveradress)/.exec(message);
  return m ? m[1]! : null;
}
