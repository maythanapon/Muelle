import { checkDesign, type Design } from "@/lib/mascot.js";

export type Status = "pending" | "approved" | "rejected" | "reported";
export interface Mascot {
  id: string;
  design: Design;
  author: string | null;
  created: string;
  likes?: number;
  uses?: number;
}
export interface Reviewed extends Mascot {
  status: Status;
  feedback: string | null;
  reports: number;
}
/** One sent from this browser: the key follows it and takes it down. */
export interface Sent {
  id: string;
  key: string;
  design: Design;
}

const API = "/api/mascots";
const STORE = "muelle-mascots";

export class Refusal extends Error {}

async function answer(response: Response) {
  const body = await response.json().catch(() => ({}));
  if (!response.ok)
    throw new Refusal(typeof body.problem === "string" ? body.problem : "unavailable");
  return body;
}

export const ask = async (query: Record<string, string>, signal?: AbortSignal) =>
  answer(await fetch(`${API}?${new URLSearchParams(query)}`, { signal }));

export const tell = async (body: Record<string, unknown>) =>
  answer(
    await fetch(API, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    }),
  );

/** Checked again before it is drawn: the page trusts no answer. */
export function readMascot<T extends Mascot>(value: T): T | null {
  const design = checkDesign(value?.design);
  return design && typeof value.id === "string" ? { ...value, design } : null;
}

export function sentFromHere(): Sent[] {
  try {
    const all: Sent[] = JSON.parse(localStorage.getItem(STORE) ?? "[]");
    return all.filter(
      (one) => typeof one.id === "string" && typeof one.key === "string" && checkDesign(one.design),
    );
  } catch {
    return [];
  }
}

/** Whether it could be kept: without it the mascot cannot be followed. */
export function keepSent(all: Sent[]): boolean {
  try {
    localStorage.setItem(STORE, JSON.stringify(all));
    return true;
  } catch {
    return false;
  }
}
