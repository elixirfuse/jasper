// Inline title and media embeds in the real index.html shell, stubbed backend.
// 1. Boot runs translateDOMTree(document.body) AFTER the restored tab mounts;
//    the leaf's title elements must not carry data-i18n-text, or every
//    restored note showed "Welcome" as its title.
// 2. An attachment tab hides the inline title instead of keeping the previous
//    note's name above the file.
// 3. The reading-view sanitizer keeps the <video>/<audio> the renderer emits
//    for media embeds (parse/render.rs::emit_link).
const { test, expect } = require('@playwright/test');

test('restored note title survives translation; attachments hide it; media embeds sanitize', async ({ page }) => {
  const errors = [];
  page.on('pageerror', err => errors.push(err.message));
  await page.goto('/index.html');

  const result = await page.evaluate(async () => {
    const tick = () => new Promise(r => setTimeout(r, 50));
    const leafTitle = () => _leafEl(state.workspace.activeLeafId, 'inline-title');
    const headerTitle = () => _leafEl(state.workspace.activeLeafId, 'active-file-title');
    api.readFile = async () => 'body text';
    api.getResourceUrl = async path => 'data:,' + path;

    openFileInEditor('Media', 'Media.md');
    await tick();
    translateDOMTree(document.body); // what boot does after renderWorkspaceTree()
    const note = { inline: leafTitle().textContent, header: headerTitle().textContent };

    openFileInEditor('clip.mp4', 'clip.mp4');
    await tick();
    const attachment = {
      inlineDisplay: getComputedStyle(leafTitle()).display,
      inlineText: leafTitle().textContent,
    };

    openFileInEditor('Media', 'Media.md');
    await tick();
    const back = getComputedStyle(leafTitle()).display;

    const box = document.createElement('div');
    box.innerHTML = _sanitizeHtml('<p><video src="clip.mp4" controls=""></video><audio src="a.mp3" controls=""></audio></p>');
    const video = box.querySelector('video');
    const audio = box.querySelector('audio');
    return {
      note, attachment, back,
      video: video && { src: video.getAttribute('src'), controls: video.hasAttribute('controls') },
      audio: audio && { src: audio.getAttribute('src'), controls: audio.hasAttribute('controls') },
    };
  });

  expect(result.note).toEqual({ inline: 'Media', header: 'Media' });
  expect(result.attachment.inlineDisplay).toBe('none');
  expect(result.attachment.inlineText).not.toBe('Media');
  expect(result.back).not.toBe('none');
  expect(result.video).toEqual({ src: 'clip.mp4', controls: true });
  expect(result.audio).toEqual({ src: 'a.mp3', controls: true });
  expect(errors).toEqual([]);
});
