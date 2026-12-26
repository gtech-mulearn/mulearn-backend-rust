// The personas the run logs in as (tools/e2e_personas.py writes .auth/personas.json) and where their saved
// logins live. The admin's password is read from E2E_ADMIN_PASSWORD at run time and never written to a file.
import fs from "node:fs";
import path from "node:path";

export type Persona = {
  key: string;
  label: string;
  does: string;
  muid?: string;
  name?: string;
  role?: string;
  password?: string;
  password_env?: string;
  missing?: boolean;
  seeded?: boolean;
  verified_roles?: number;
};

export const AUTH_DIR = path.join(__dirname, "..", ".auth");
export const OUT_DIR = path.join(__dirname, "..", "out");

export function personas(): Persona[] {
  return JSON.parse(fs.readFileSync(path.join(AUTH_DIR, "personas.json"), "utf8"));
}

export function passwordOf(p: Persona): string | undefined {
  return p.password_env ? process.env[p.password_env] : p.password;
}

export const statePath = (key: string) => path.join(AUTH_DIR, `${key}.state.json`);

export function writeOut(name: string, data: unknown): void {
  fs.mkdirSync(path.dirname(path.join(OUT_DIR, name)), { recursive: true });
  fs.writeFileSync(path.join(OUT_DIR, name), JSON.stringify(data, null, 1));
}
