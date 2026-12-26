export interface TestDsn {
  host: string;
  port: number;
  user: string;
  dbname: string;
  raw: string;
}

export function validateTestDsn(raw: string, options?: {admin?: boolean}): TestDsn;
export function requireTestDatabase(options?: {admin?: boolean}): TestDsn;
export function withDatabase(raw: string, dbname: string): string;
export function withUser(raw: string, user: string): string;
