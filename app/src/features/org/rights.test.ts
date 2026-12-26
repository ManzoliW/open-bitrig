import { expect, test } from "vitest";
import type { Member } from "../../proto/Member";
import type { OrgInfo } from "../../proto/OrgInfo";
import type { Role } from "../../proto/Role";
import { mayRemoveMember } from "./rights";

const org = (role: Role): OrgInfo => ({ hub: "hub", org: "Acme", me: { id: "u-1", name: "Olga" }, role });
const member = (id: string, role: Role): Member => ({ id, name: id, role, joined_ms: 0 });

test("removing is offered as rigd allows it, and never for oneself", () => {
  expect(mayRemoveMember(org("owner"), member("u-2", "owner"))).toBe(true);
  expect(mayRemoveMember(org("admin"), member("u-2", "member"))).toBe(true);
  expect(mayRemoveMember(org("admin"), member("u-2", "admin"))).toBe(false);
  expect(mayRemoveMember(org("member"), member("u-2", "member"))).toBe(false);
  expect(mayRemoveMember(org("owner"), member("u-1", "owner"))).toBe(false);
});
