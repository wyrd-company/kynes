import { createHash, createPrivateKey, generateKeyPairSync, type KeyObject, randomBytes, sign } from "node:crypto";
import { readFileSync } from "node:fs";
import type { APIRequestContext } from "@playwright/test";

/** The one client of the development service, `examples/dev-service.rs`. */
export const CLIENT = "development";

/** The private key of that client, which protects nothing. */
const keyFile = new URL("../../examples/development-client-key", import.meta.url);

/** The fields of SSH data, each of which has its length in front. */
function fields(data: Buffer): Buffer[] {
  const found: Buffer[] = [];
  for (let at = 0; at + 4 <= data.length; ) {
    const end = at + 4 + data.readUInt32BE(at);
    found.push(data.subarray(at + 4, end));
    at = end;
  }
  return found;
}

function field(data: string | Buffer): Buffer {
  const bytes = Buffer.from(data as string);
  const length = Buffer.alloc(4);
  length.writeUInt32BE(bytes.length);
  return Buffer.concat([length, bytes]);
}

/** An Ed25519 key: its public key in SSH wire format, and the private key as Node takes it. */
interface Key {
  publicKey: Buffer;
  privateKey: KeyObject;
}

/** Reads the unencrypted key of the development client. */
function readKey(): Key {
  const file = Buffer.from(readFileSync(keyFile, "utf8").replace(/-----.*?-----|\s/g, ""), "base64");
  // After "openssh-key-v1\0": the cipher, the derivation, its options, the number of keys, the public key and the private part.
  const start = "openssh-key-v1\0".length;
  const [cipher, derivation, options] = fields(file.subarray(start));
  const keys = start + 12 + cipher.length + derivation.length + options.length + 4;
  const [publicKey, privatePart] = fields(file.subarray(keys));
  // The private part starts with two check numbers. The key's third field is the seed and the public key.
  const seed = fields(privatePart.subarray(8))[2].subarray(0, 32);
  const pkcs8 = Buffer.concat([Buffer.from("302e020100300506032b657004220420", "hex"), seed]);
  return { publicKey, privateKey: createPrivateKey({ key: pkcs8, format: "der", type: "pkcs8" }) };
}

/** A key that nobody has seen before. */
export function newKey(): Key {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const raw = Buffer.from(publicKey.export({ format: "jwk" }).x as string, "base64url");
  return { publicKey: Buffer.concat([field("ssh-ed25519"), field(raw)]), privateKey };
}

/** The key as a line of an OpenSSH `.pub` file, without a comment. */
export const publicKeyLine = (key: Key) => `ssh-ed25519 ${key.publicKey.toString("base64")}`;

/** The key's fingerprint, as `ssh-keygen -l` prints it. */
export const fingerprintOf = (key: Key) =>
  `SHA256:${createHash("sha256").update(key.publicKey).digest("base64").replace(/=+$/, "")}`;

const sha256 = (data: string | Buffer) => createHash("sha256").update(data).digest("hex");

/** The headers that prove that the holder of `key` sends `body` to `target`, as `docs/specifications/http-api.yml` defines them. */
function proof(key: Key, method: string, origin: string, target: string, body: string): Record<string, string> {
  const { publicKey, privateKey } = key;
  const timestamp = String(Math.floor(Date.now() / 1000));
  const nonce = randomBytes(16).toString("base64url");
  const message = [method, origin, target, sha256(body), timestamp, nonce, sha256(publicKey)].join("\n");
  const digest = createHash("sha512").update(message).digest();
  const magic = Buffer.from("SSHSIG");
  const common = [field("kynes-agent-v1"), field(""), field("sha512")];
  const signature = sign(null, Buffer.concat([magic, ...common, field(digest)]), privateKey);
  const version = Buffer.from([0, 0, 0, 1]);
  const signed = field(Buffer.concat([field("ssh-ed25519"), field(signature)]));
  return {
    "Kynes-Timestamp": timestamp,
    "Kynes-Nonce": nonce,
    "Kynes-Signature": Buffer.concat([magic, version, field(publicKey), ...common, signed]).toString("base64"),
  };
}

/** Submits a request for the token `data` describes, as `kynes request` does from that client. */
export function submitRequest(request: APIRequestContext, baseURL: string, data: object) {
  return post(request, baseURL, readKey(), "/api/agent/requests", {
    kind: "token",
    "pickup-hash": sha256(randomBytes(32)),
    ...data,
  });
}

/** Enrolls `key`, as `kynes enroll` does, with the proposed name when there is one. */
export function enroll(request: APIRequestContext, baseURL: string, key: Key, label?: string) {
  return post(request, baseURL, key, "/api/agent/enroll", { label });
}

function post(request: APIRequestContext, baseURL: string, key: Key, target: string, data: object) {
  const body = JSON.stringify(data);
  return request.post(`${baseURL}${target}`, {
    headers: { ...proof(key, "POST", new URL(baseURL).origin, target, body), "Content-Type": "application/json" },
    data: body,
  });
}
