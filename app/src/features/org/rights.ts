// What the panel offers. Only a guide: rigd refuses what is not allowed.

import type { Machine } from "../../proto/Machine";
import type { Member } from "../../proto/Member";
import type { OrgInfo } from "../../proto/OrgInfo";
import type { Sharing } from "../../proto/Sharing";

/** Admins remove members; only owners remove admins and owners. */
export function mayRemoveMember(org: OrgInfo, member: Member): boolean {
  if (member.id === org.me?.id) return false;
  return org.role === "owner" || (org.role === "admin" && member.role === "member");
}

export function mayRemoveMachine(org: OrgInfo, machine: Machine): boolean {
  return org.role === "owner" || org.role === "admin" || machine.owner.id === org.me?.id;
}

export function accessText(machine: Machine): string {
  switch (machine.access) {
    case "allowed":
      return "you can use it";
    case "ask":
      return "its owner has to allow you";
    case "refused":
      return "private";
  }
}

export function sharingText(sharing: Sharing): string {
  switch (sharing) {
    case "private":
      return "Only me";
    case "ask":
      return "Members I allow";
    case "org":
      return "Every member";
  }
}
