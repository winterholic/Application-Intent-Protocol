// 생성 파일. V1 typed facts의 호출자 읽기 계약. 손으로 고치지 않는다.
export type Id<R extends string> = string & { readonly __resource?: R };

export const idWire = "decimal-string-v13";

export interface Contract {
}

export const applyContractVersion = "typed-apply-v14";
export interface ApplyContract {
  "Order.confirm": {
    idInput: Id<"Order">;
    idOutput: Id<"Order">;
    targets: "id";
    maxRows: 5;
    where: {
    };
  };
  "Product.take": {
    idInput: Id<"Product">;
    idOutput: Id<"Product">;
    input: {
      qty: number; /** 1..100 */
    };
    targets: "id";
    maxRows: 5;
    where: {
    };
  };
}
export const applyInputDescriptors = {"Product.take":{"input":{"qty":{"range":[1,100],"ty":"Int"}}}} as const;

export const bundleLimits = { maxOps: 20, maxRows: 1000, maxSteps: 10 } as const;
export interface CreateContract {
  "Copy": { idOutput: Id<"Copy">; fields: { folder: Id<"Folder">; }; optional: never };
  "Log": { idOutput: Id<"Log">; fields: { note: string; owner: Id<"Member">; }; optional: never };
  "Slot": { idOutput: Id<"Slot">; fields: { owner: Id<"Member">; taken: boolean; }; optional: never };
}
export interface ComposeContract {
  "Order": { idInput: Id<"Order">; idOutput: Id<"Order">; maxRows: 5; transitions: "confirm"; self: false; creates: { "Log": { idOutput: Id<"Log">; fields: { note: string; owner: Id<"Member">; }; optional: never; sources: { "owner": Id<"Member">; }; constants: "note" } } };
  "Room": { idInput: Id<"Room">; idOutput: Id<"Room">; maxRows: 3; transitions: "touch"; self: false; creates: { "Slot": { idOutput: Id<"Slot">; fields: { owner: Id<"Member">; taken: boolean; }; optional: never; sources: { "owner": Id<"Member">; }; constants: "taken" } } };
  "Ticket": { idInput: Id<"Ticket">; idOutput: Id<"Ticket">; maxRows: 1; transitions: never; self: false; creates: { "Copy": { idOutput: Id<"Copy">; fields: { folder: Id<"Folder">; }; optional: never; sources: { "folder": Id<"Folder">; }; constants: never } } };
}

import type { ApplyBinding, WriteBinding } from "../../spike-v5-sdk/sdk/generic.ts";
export const contractFingerprint = "92b9a48d81f536210f3a81a2a3a653cc7104e653941317b134d5955038fa0cc5";
export const contract: ApplyBinding<Contract, ApplyContract> & WriteBinding<CreateContract, ComposeContract> = { fingerprint: "92b9a48d81f536210f3a81a2a3a653cc7104e653941317b134d5955038fa0cc5", idWire: "decimal-string-v13" };
