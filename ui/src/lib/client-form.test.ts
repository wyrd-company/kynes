import { describe, expect, it } from "vitest";
import { ApiError } from "@/lib/api";
import { type CaForm, caErrors, caRefusal, clientNameError, emptyCaForm, toNewCa } from "@/lib/client-form";

const KEY = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIClxbzO77LnV81eK8S3udvuRxYWcrmycRLgtvZyU+Ijd";
const form = (change: Partial<CaForm>): CaForm => ({
  ...emptyCaForm(),
  label: "Workspaces",
  publicKey: KEY,
  ...change,
});

describe("clientNameError", () => {
  it("takes what the service takes", () => {
    for (const name of ["a", "0", "build-box", "build_box", "a".repeat(63)])
      expect(clientNameError(name)).toBeUndefined();
  });

  it("says what is wrong with any other name", () => {
    expect(clientNameError("")).toBe("Give the client a name.");
    for (const name of ["Build Box", "-box", "_box", "bücher", "box\n", " box", "a".repeat(64)])
      expect(clientNameError(name), name).toMatch(/lower-case letters/);
  });
});

describe("toNewCa", () => {
  it("sends the key or the URL, whichever is chosen, and no principals when any is allowed", () => {
    const both = { publicKey: ` ${KEY}\n`, url: " https://ca.example.com/key " };
    expect(toNewCa(form({ ...both, label: " Workspaces " }))).toEqual({ label: "Workspaces", "public-key": KEY });
    expect(toNewCa(form({ ...both, source: "url", principals: " \n" }))).toEqual({
      label: "Workspaces",
      url: "https://ca.example.com/key",
    });
  });

  it("reads one principal from each line that is not blank", () => {
    expect(toNewCa(form({ principals: " one\ntwo\r\n\n \nthree \n" }))).toMatchObject({
      "allowed-principals": ["one", "two", "three"],
    });
  });
});

describe("caErrors", () => {
  it("finds nothing wrong with a complete form", () => {
    expect(caErrors(form({ principals: "one\ntwo" }))).toEqual({});
    expect(caErrors(form({ source: "url", publicKey: "", url: "https://ca.example.com/key" }))).toEqual({});
  });

  it("asks for the label and the chosen source only", () => {
    expect(Object.keys(caErrors(emptyCaForm()))).toEqual(["label", "publicKey"]);
    expect(Object.keys(caErrors({ ...emptyCaForm(), source: "url" }))).toEqual(["label", "url"]);
    expect(caErrors(form({ label: "x".repeat(201) })).label).toMatch(/200 characters/);
  });

  it("refuses a line that is not one name, and never reads it as several names or as none", () => {
    for (const line of ["build box", "one,two", "one, two", ",", "one\ttwo"]) {
      const written = form({ principals: `tools\n${line}` });
      expect(caErrors(written).principals, line).toContain(`“${line}” cannot be a client's name.`);
      expect(toNewCa(written)["allowed-principals"], line).toEqual(["tools", line]);
    }
    expect(caErrors(form({ principals: "," })).principals).toBeDefined();
    expect(toNewCa(form({ principals: "," }))["allowed-principals"]).toEqual([","]);
  });

  it("counts the label without the space around it, as it is sent", () => {
    const label = "x".repeat(200);
    expect(caErrors(form({ label: `  ${label} ` }))).toEqual({});
    expect(toNewCa(form({ label: `  ${label} ` })).label).toBe(label);
    expect(caErrors(form({ label: ` ${label}x ` })).label).toMatch(/200 characters/);
  });

  it("names the principal that is wrong or repeated", () => {
    expect(caErrors(form({ principals: "one\nTwo" })).principals).toMatch(/^“Two” cannot be/);
    expect(caErrors(form({ principals: "one\ntwo\none" })).principals).toBe("one is listed twice.");
  });
});

describe("caRefusal", () => {
  const url = form({ source: "url", url: "https://ca.example.com/key" });
  const invalid = (field: string) => new ApiError(422, "invalid-request", "this is not a URL", field);

  it("puts the service's reason at the field it names", () => {
    expect(caRefusal(invalid("url"), url)).toEqual({ url: "This is not a URL." });
    expect(caRefusal(invalid("public-key"), form({}))).toEqual({ publicKey: "This is not a URL." });
    expect(caRefusal(invalid("allowed-principals[1]"), form({}))).toEqual({ principals: "This is not a URL." });
    expect(caRefusal(invalid("elsewhere"), form({}))).toEqual({ form: "This is not a URL." });
  });

  it("puts a CA that is there already and a failed fetch at the source", () => {
    const exists = new ApiError(409, "client-ca-exists", "Another client CA has this public key or this URL.");
    expect(caRefusal(exists, url)).toEqual({ url: exists.message });
    expect(caRefusal(exists, form({}))).toEqual({ publicKey: exists.message });
    expect(caRefusal(new ApiError(502, "client-ca-fetch-failed", "timed out"), url).url).toMatch(/could not fetch/);
  });

  it("puts anything else at the form", () => {
    expect(caRefusal(new ApiError(503, "storage-unavailable", "/var/lib"), url).form).toMatch(
      /cannot reach its database/,
    );
  });
});
