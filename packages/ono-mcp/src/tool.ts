import type { Otp } from "ono-otp/contract";
import { Account } from "#src/account";
import { failure, success, ToolFailure, toToolError } from "#src/errors";
import type { Family, ToolResult } from "#src/errors";
import type { Field, JsonSchema } from "#src/schema";

export type ToolDefinition = {
  name: string;
  description: string;
  inputSchema: JsonSchema;
  annotations: { readOnlyHint: boolean; destructiveHint: boolean };
};

export type Tool = {
  definition: ToolDefinition;
  call: (otp: Otp, args: unknown) => Promise<ToolResult>;
};

type Spec<Args> = {
  name: string;
  description: string;
  family: Family;
  input: Field<Args>;
  effect: "read" | "write" | "destroy";
  run: (account: Account, args: Args) => Promise<Record<string, unknown>>;
};

export function define<Args>({ name, description, family, input, effect, run }: Spec<Args>): Tool {
  return {
    definition: {
      name, description, inputSchema: input.schema,
      annotations: { readOnlyHint: effect === "read", destructiveHint: effect === "destroy" },
    },
    async call(otp, args) {
      try {
        if (!input.is(args)) {
          const issue = input.issue(args, "") ?? { path: "", reason: "are invalid", kind: "argument" };
          throw new ToolFailure({ type: "issue", issue });
        }
        const result = await run(new Account(otp), args);
        if (name !== "agents_submission") return success(result);
        const { record, ...body } = result;
        return success(body, typeof record === "string" ? record : undefined);
      } catch (error) {
        if (error instanceof ToolFailure) return failure(toToolError(name, family, error));
        throw error;
      }
    },
  };
}
