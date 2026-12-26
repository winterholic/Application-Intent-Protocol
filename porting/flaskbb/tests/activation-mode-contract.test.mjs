import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import {fileURLToPath} from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const appAip = fs.readFileSync(path.join(here, '..', 'app.aip'), 'utf8');
const ui = fs.readFileSync(path.join(here, '..', 'ui', 'app.py'), 'utf8');

function resource(source, name) {
  const start = source.indexOf(`resource ${name} {`);
  assert.notEqual(start, -1, `missing resource ${name}`);
  const next = source.indexOf('\nresource ', start + 1);
  return source.slice(start, next < 0 ? undefined : next);
}

test('AIP effective activation accepts raw true or only an exact false boolean setting', () => {
  assert.match(appAip, /predicate canUseAccount\(viewer: User\?\) = viewer != null and \(viewer\.activated or exists Setting where key = "activate_account" and value_type = "boolean" and value_json = "false"\)/);
  const deletion = appAip.match(/predicate canDeletePost\([^\n]+/s)?.[0] ?? '';
  assert.match(deletion, /canUseAccount\(viewer\)/);
  assert.doesNotMatch(deletion, /viewer\.activated/);
  assert.match(appAip, /allow canUseAccount\(actor\) and published and canDeletePost\(actor, this\)/);
  assert.match(appAip, /predicate hasGroup\([^\n]+canUseAccount\(viewer\)/);
  const user = resource(appAip, 'User');
  assert.match(user, /activated: Bool/);
  assert.match(user, /allow actor = this and canUseAccount\(actor\)/);
  assert.match(user, /allow actor\.primary_group\.admin and canUseAccount\(actor\)/);
  for (const guard of ['viewer.primary_group.admin', 'viewer.primary_group.super_mod', 'ForumModerator', 'targetPost.user = viewer', 'canReadForum(viewer, targetPost.topic.forum)', 'not targetPost.topic.locked', 'not targetPost.topic.forum.locked', 'editpost']) {
    assert.ok(deletion.includes(guard), `deletion authorization lost ${guard}`);
  }
});

test('account-use predicates and authentication guards share the mode-aware policy', () => {
  for (const name of ['canViewHidden', 'canModerateForum', 'canStartTopic', 'canReply', 'canDeleteTopic', 'canReviewReports']) {
    const predicate = appAip.match(new RegExp(`^predicate ${name}\\([^\\n]+$`, 'm'))?.[0] ?? '';
    assert.match(predicate, /canUseAccount\(viewer\)/, `${name} must use the activation-mode policy`);
    assert.doesNotMatch(predicate, /viewer\.activated/);
  }
  assert.doesNotMatch(appAip, /actor\.activated/,
    'actor activation checks at authentication guards must route through canUseAccount');
  const user = resource(appAip, 'User');
  assert.match(user, /allow actor = this and canUseAccount\(actor\)/,
    'profile authentication guard is mode-aware even though it does not change activation state');
  assert.match(user, /patch primary_group, activated/,
    'the actual administrative activation state transition remains raw');
});

test('only the activation Setting row becomes readable to session actors', () => {
  const setting = resource(appAip, 'Setting');
  assert.match(setting, /rows read when .*this\.key = "activate_account".*actor != null/s);
  const groups = resource(appAip, 'SettingsGroup');
  assert.match(groups, /rows read when actor\.primary_group\.admin or actor\.primary_group\.super_mod/);
  assert.match(setting, /rows read when actor\.primary_group\.admin or actor\.primary_group\.super_mod or \(this\.key = "activate_account" and actor != null\)/);
});

test('only keyed Post and Topic deletion opt into allow access and recheck complete first-post readiness', () => {
  const readiness = appAip.match(/^predicate firstPostMetadataReady\([^\n]+$/m)?.[0] ?? '';
  assert.match(readiness, /exists TopicFirstPost where topic = targetTopic and post\.topic = targetTopic/);
  const firstDelete = appAip.match(/^predicate isDeleteFirstPost\([^\n]+$/m)?.[0] ?? '';
  assert.match(firstDelete, /exists TopicFirstPost where topic = targetPost\.topic and post = targetPost/);

  const topic = resource(appAip, 'Topic');
  const post = resource(appAip, 'Post');
  assert.match(topic, /transition delete \{[\s\S]*?firstPostMetadataReady\(this\)[\s\S]*?\n  \}/);
  assert.match(post, /transition delete \{[\s\S]*?firstPostMetadataReady\(this\.topic\)[\s\S]*?isFirstPost\(this\)[\s\S]*?\n  \}/);
  assert.match(topic, /expose apply delete \{ target id; bulk maxRows 1; targetAccess allow \}/);
  assert.match(post, /expose apply delete \{ target id; bulk maxRows 1; targetAccess allow \}/);
  assert.equal((appAip.match(/targetAccess allow/g) ?? []).length, 2);
  assert.match(appAip, /predicate isFirstPost\(targetPost: Post\) = exists TopicFirstPost where post = targetPost/,
    'shared first-post behavior outside delete remains intact');
});

test('UI checks the session actor and existing User through one narrow Setting read', () => {
  assert.match(ui, /from activation import can_use_account/);
  assert.match(ui, /def _can_use_account\(client, user\):/);
  assert.equal((ui.match(/"read": "Setting"/g) ?? []).length, 1);
  assert.match(ui, /"select": \["id", "key", "value_type", "value_json"\]/);
  assert.match(ui, /"field": "key", "op": "eq", "value": "activate_account"/);
  assert.match(ui, /if raw_activated is True:\n\s+return True/);
  assert.match(ui, /except Exception:\n\s+app\.logger\.warning\("AIP activation setting unavailable; denying account"\)\n\s+return False/);
  assert.match(ui, /if not users or not _can_use_account\(client, users\[0\]\):/);
  assert.match(ui, /if not user_rows or not _can_use_account\(client, user_rows\[0\]\):/);
  assert.match(ui, /"read": "User"[\s\S]{0,220}"field": "id"[\s\S]{0,120}session_info\["actorId"\]/);
});
