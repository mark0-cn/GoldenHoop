// Run from a fresh npm project with the packed archive and a disposable local API.
import { strict as assert } from "node:assert";
import { randomUUID } from "node:crypto";
import { setTimeout as sleep } from "node:timers/promises";
import { Client } from "@goldenhoop/client";

const { GOLDENHOOP_ENDPOINT: endpoint, GOLDENHOOP_API_TOKEN: token,
  GOLDENHOOP_TEST_PROFILE: profile, GOLDENHOOP_TEST_IMAGE: image } = process.env;
assert.ok(profile && image && token && endpoint, "Missing GoldenHoop test configuration");
const client = new Client(endpoint, token);
assert.ok((await client.profiles()).some(p => p.id === profile && p.availability === "available"));
const spec = {profile, image, ttl_seconds: 300};
const admission = randomUUID();
const sandbox = await client.create(spec, admission);
try {
  const file = Buffer.from([0, 10, 255, 42]);
  await client.writeFile(sandbox.id, "input.bin", file);
  assert.deepEqual(await client.readFile(sandbox.id, "input.bin"), file);
  const key = randomUUID();
  const command = {argv:["/bin/cat", "/workspace/input.bin"]};
  const execution = await client.start(sandbox.id, command, key);
  const replay = await client.start(sandbox.id, command, key);
  assert.equal(replay.id, execution.id);
  const resumed = new Client(endpoint, token);
  const result = await resumed.observe(sandbox.id, execution.id);
  assert.equal(result.execution.state, "succeeded");
  assert.equal(result.execution.cleanup, "complete");
  assert.equal(result.execution.output_truncated, false);
  assert.deepEqual(result.stdout, file);
  const pending = await client.start(sandbox.id, {argv:["/bin/sleep","60"]}, randomUUID());
  const deadline = performance.now() + 15000;
  while ((await client.execution(pending.id)).state !== "running") {
    assert.ok(performance.now() < deadline, "Cancellation target did not start");
    await sleep(100);
  }
  await client.cancel(pending.id);
  const cancelled = await client.observe(sandbox.id, pending.id);
  assert.equal(cancelled.execution.state, "cancelled");
  assert.equal(cancelled.execution.cleanup, "complete");
} finally {
  const final = await client.terminate(sandbox.id, randomUUID());
  assert.equal(final.cleanup, "complete");
}
console.log("TypeScript archive passed file, command replay, SSE, cancellation and cleanup checks");
