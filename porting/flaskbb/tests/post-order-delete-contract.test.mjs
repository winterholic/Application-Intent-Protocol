import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import test from 'node:test';

const app = readFileSync(new URL('../app.aip', import.meta.url), 'utf8');
const importSql = readFileSync(new URL('../seed/post_order_import.py', import.meta.url), 'utf8');
const upstream = readFileSync(new URL('../upstream/flaskbb/forum/models.py', import.meta.url), 'utf8');
const postStart = app.indexOf('resource Post {');
const postEnd = app.indexOf('resource PostOrder {', postStart);
const post = app.slice(postStart, postEnd);
const deleteStart = post.indexOf('transition delete {');
const deleteEnd = post.indexOf('expose apply delete', deleteStart);
const deletion = post.slice(deleteStart, deleteEnd);
const forumStart = deletion.indexOf('update Forum');
const topicStart = deletion.indexOf('update Topic');
const forumUpdate = deletion.slice(forumStart, topicStart);

test('pinned upstream delete predicates and each ordering source remain explicit', () => {
  const postDelete = upstream.slice(upstream.indexOf('    def delete(self):'), upstream.indexOf('    def hide(self, user):'));
  const dealStart = upstream.indexOf('    def _deal_with_last_post(self):');
  const dealEnd = upstream.indexOf('    def _update_counts(self):', dealStart);
  const deal = upstream.slice(dealStart, dealEnd);
  const topicStart = upstream.indexOf('class Topic(');
  const topicDeleteStart = upstream.indexOf('    def delete(self):', topicStart);
  const topicDeleteEnd = upstream.indexOf('    def hide(self, user):', topicDeleteStart);
  const topicDelete = upstream.slice(topicDeleteStart, topicDeleteEnd);
  const forumStart = upstream.indexOf('    def update_last_post(self, commit=True):');
  const forumEnd = upstream.indexOf('    def update_read(', forumStart);
  const forumRefresh = upstream.slice(forumStart, forumEnd);

  assert.match(postDelete, /if self\.topic\.first_post == self:[\s\S]*?self\.topic\.delete\(\)[\s\S]*?return self[\s\S]*?db\.session\.delete\(self\)[\s\S]*?self\._deal_with_last_post\(\)/);
  assert.match(deal, /if self\.topic\.last_post == self:[\s\S]*?if self\.topic\.last_post == self\.topic\.forum\.last_post:[\s\S]*?order_by\(\s*Post\.id\.desc\(\)\s*\)/);
  assert.match(topicDelete, /if forum\.last_post_id is None or[\s\\]*self\.last_post_id == forum\.last_post_id:[\s\S]*?forum\.update_last_post\(commit=False\)/);
  assert.match(forumRefresh, /order_by\(Post\.date_created\.desc\(\)\)/);
  assert.match(forumRefresh, /if last_post != self\.last_post:[\s\S]*?self\.last_post_created = last_post\.date_created[\s\S]*?else:[\s\S]*?self\.last_post_created = None/);
});

test('first-post Topic.delete uses the pinned CanDeletePost authorization boundary', () => {
  const requirements = readFileSync(new URL('../upstream/flaskbb/utils/requirements.py', import.meta.url), 'utf8');
  const source = requirements.slice(requirements.indexOf('CanEditPost = Or('), requirements.indexOf('CanPostReply = Or('));
  assert.match(source, /CanEditPost = Or\([\s\S]*IsAtleastSuperModerator[\s\S]*IsModeratorInForum\(\), Has\("editpost"\)[\s\S]*CanAccessForum\(\), IsSameUser\(\), Has\("editpost"\), TopicNotLocked\(\)[\s\S]*\)\s*CanDeletePost = CanEditPost/);

  const firstPostPolicy = app.match(/predicate canDeleteFirstPost\([\s\S]*?(?=\npredicate )/)?.[0] ?? '';
  assert.match(firstPostPolicy, /canUseAccount\(viewer\)/);
  assert.match(firstPostPolicy, /exists TopicFirstPost where topic = targetTopic and canDeletePost\(viewer, post\)/);
  const topicStart = app.indexOf('resource Topic {');
  const topicDeleteStart = app.indexOf('  transition delete {', topicStart);
  const topicDeleteEnd = app.indexOf('  expose apply delete', topicDeleteStart);
  assert.match(app.slice(topicDeleteStart, topicDeleteEnd), /allow firstPostMetadataReady\(this\) and canDeleteFirstPost\(actor, this\)/,
    'first-post deletion must not inherit canDeleteTopic deletetopic/global-mod branches');
});

test('reply deletion authorization matches CanEditPost across membership and both lock flags', () => {
  const predicate = app.match(/^predicate canDeletePost\([^\n]+$/m)?.[0] ?? '';
  assert.equal(predicate,
    'predicate canDeletePost(viewer: User?, targetPost: Post?) = canUseAccount(viewer) and targetPost != null and ((viewer.primary_group.admin or viewer.primary_group.super_mod or exists UserGroup where user = viewer and (group.admin or group.super_mod)) or (exists ForumModerator where forum = targetPost.topic.forum and user = viewer and (viewer.primary_group.editpost or exists UserGroup where user = viewer and group.editpost)) or (targetPost.user = viewer and canReadForum(viewer, targetPost.topic.forum) and not targetPost.topic.locked and not targetPost.topic.forum.locked and (viewer.primary_group.editpost or exists UserGroup where user = viewer and group.editpost)))',
    'only global admin/supermoderator, actual forum moderators with editpost, or accessible unlocked-topic owners with editpost may delete; mod, deletetopic, publication and hidden-read status do not widen/narrow CanDeletePost');
});

test('imported Forum fallback selects source ID 52 when date order selects 51', () => {
  const orderField = /order by candidate\.([a-z_]+)/.exec(forumUpdate)?.[1];
  assert.equal(orderField, 'source_order', 'Forum fallback must match upstream Post.id DESC via imported PostOrder');

  const remaining = [
    {sourceOrder: 51, date: '2026-01-02'},
    {sourceOrder: 52, date: '2026-01-01'},
  ];
  const orderBySourceId = [...remaining].sort((a, b) => b.sourceOrder - a.sourceOrder)[0];
  assert.equal(orderBySourceId.sourceOrder, 52);
  assert.equal(orderField === 'source_order' ? orderBySourceId.sourceOrder :
    [...remaining].sort((a, b) => b.date.localeCompare(a.date))[0].sourceOrder, 52);
});

test('Post.delete changes Forum projection only when the deleted Post is both Topic.last_post and Forum.last_post', () => {
  assert.match(forumUpdate, /update Forum when postIsForumLast\(this\) where id = this\.forum/,
    'upstream _deal_with_last_post preserves Forum fields unless the deleted post is also the Forum last post');
  const predicate = app.match(/^predicate postIsForumLast\([^\n]+$/m)?.[0] ?? '';
  assert.match(predicate, /targetPost\.topic\.last_post = targetPost and targetPost\.forum\.last_post = targetPost/,
    'both pre-state pointers must name the deleted Post');
  assert.match(forumUpdate, /order by candidate\.source_order\.id/);
  // The target row is still present while effects run, so every replacement selector must exclude it explicitly.
  for (const field of ['last_post', 'last_post_user', 'last_post_title', 'last_post_username', 'last_post_created']) {
    const assignment = forumUpdate.match(new RegExp(`^\\s+${field}\\s*=([^\\n]+)`, 'm'))?.[1] ?? '';
    assert.match(assignment, /candidate\.id != this\.id/, `${field} replacement must exclude the Post being deleted`);
  }
});

test('Post.delete updates Topic only when the deleted Post is Topic.last_post', () => {
  assert.match(deletion, /update Topic when postIsTopicLast\(this\) and topicHasRemainingReply\(this\)/);
  assert.match(deletion, /update Topic when postIsTopicLast\(this\) and not topicHasRemainingReply\(this\)/);
  assert.match(deletion.slice(topicStart), /order by candidate\.source_order\.id/);
  assert.match(deletion, /^\s+delete$/m, 'Post.delete is a physical delete');
});

test('PostOrder importer binds original Post IDs directly to source_order', () => {
  assert.match(importSql, /post_order\(id,post_id\)\s+OVERRIDING SYSTEM VALUE VALUES/);
  assert.match(importSql, /SET source_order_id=\{row\['source_id'\]\}/);
});

test('the legacy migration fixture removes the new nullable Topic pointer field including its delete policy', () => {
  const migrationTest = readFileSync(new URL('./post-order-migrate-legacy.mjs', import.meta.url), 'utf8');
  assert.match(migrationTest, /last_post: Post\? on delete set null/,
    'the preceding-schema fixture must anchor the active definition spelling');
});
