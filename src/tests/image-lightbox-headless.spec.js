// Image lightbox headless test. Coverage + manual residuals are listed in
// image-lightbox-headless.html's header comment.

const { test, expect } = require('@playwright/test');

const st = page => page.evaluate(() => window.__lbState());

test.describe('image lightbox — headless', () => {
  test('open, navigate, zoom, close, focus restore', async ({ page }) => {
    await page.goto('/tests/image-lightbox-headless.html');
    await page.focus('#before');

    // Open from a reading-view image.
    await page.click('#i1');
    let s = await st(page);
    expect(s.open).toBe(true);
    expect(s.role).toBe('dialog');
    expect(s.modal).toBe('true');
    expect(s.label).toBe('Image viewer');
    expect(s.counter).toBe('1 of 3'); // linked image excluded
    expect(s.zoom).toBe('100%');
    expect(s.active).toContain('image-lightbox-close');
    await expect(page.locator('.image-lightbox-close')).toHaveAttribute('aria-label', 'Close image viewer');

    // Next via key: filename decoded, query stripped, #invert carried over.
    await page.keyboard.press('ArrowRight');
    s = await st(page);
    expect(s.title).toBe('My Photo.png');
    expect(s.counter).toBe('2 of 3');
    expect(s.invert).toBe(true);
    // Next button, then wrap forward and backward.
    await page.click('.image-lightbox-next');
    expect((await st(page)).counter).toBe('3 of 3');
    await page.keyboard.press('ArrowRight');
    expect((await st(page)).counter).toBe('1 of 3');
    await page.keyboard.press('ArrowLeft');
    expect((await st(page)).counter).toBe('3 of 3');
    await page.click('.image-lightbox-prev');
    s = await st(page);
    expect(s.counter).toBe('2 of 3');

    // Keyboard zoom: + / - / 0.
    await page.keyboard.press('+');
    expect((await st(page)).zoom).toBe('125%');
    await page.keyboard.press('+');
    expect((await st(page)).zoom).toBe('156%');
    await page.keyboard.press('-');
    expect((await st(page)).zoom).toBe('125%');
    await page.keyboard.press('0');
    s = await st(page);
    expect(s.zoom).toBe('100%');
    expect(s.transform).toBe('translate(0px, 0px) scale(1)');
    // Buttons.
    await page.click('.image-lightbox-zoom-out');
    expect((await st(page)).zoom).toBe('80%');
    await page.click('.image-lightbox-zoom-reset');
    expect((await st(page)).zoom).toBe('100%');

    // Wheel zoom (up = in) and navigation resets the view.
    await page.mouse.move(400, 300);
    await page.mouse.wheel(0, -200);
    await page.waitForFunction(() => window.__lbState().zoom !== '100%');
    await page.keyboard.press('ArrowRight');
    expect((await st(page)).zoom).toBe('100%');

    // Focus trap: Tab never leaves the dialog.
    for (let i = 0; i < 8; i++) {
      await page.keyboard.press('Tab');
      expect((await st(page)).inLightbox).toBe(true);
    }
    await page.keyboard.press('Shift+Tab');
    expect((await st(page)).inLightbox).toBe(true);

    // Escape closes; a mouse-opened lightbox returns focus to the image.
    await page.keyboard.press('Escape');
    s = await st(page);
    expect(s.open).toBe(false);
    expect(s.active).toBe('i1');
    // Opened while a real control has focus: focus goes back to that control.
    await page.focus('#before');
    await page.evaluate(() => openImageLightbox(document.getElementById('i3')));
    expect((await st(page)).inLightbox).toBe(true);
    await page.keyboard.press('Escape');
    expect((await st(page)).active).toBe('before');

    // Clicking the image itself keeps it open; backdrop click closes.
    await page.click('#i3');
    expect((await st(page)).counter).toBe('3 of 3');
    await page.click('.image-lightbox-img');
    expect((await st(page)).open).toBe(true);
    await page.mouse.click(5, 300);
    expect((await st(page)).open).toBe(false);

    // Drag pans without closing.
    await page.click('#i1');
    const box = await page.locator('.image-lightbox-img').boundingBox();
    const cx = box.x + box.width / 2, cy = box.y + box.height / 2;
    await page.mouse.move(cx, cy);
    await page.mouse.down();
    await page.mouse.move(cx + 60, cy + 30, { steps: 5 });
    await page.mouse.up();
    s = await st(page);
    expect(s.open).toBe(true);
    expect(s.transform).toBe('translate(60px, 30px) scale(1)');
    await page.click('.image-lightbox-close');
    expect((await st(page)).open).toBe(false);

    // Linked images follow their link; hover-preview images are ignored.
    await page.evaluate(() => {
      document.querySelector('#linked').closest('a').addEventListener('click', e => e.preventDefault());
    });
    await page.click('#linked');
    expect((await st(page)).open).toBe(false);
    await page.click('#pv');
    expect((await st(page)).open).toBe(false);
  });
});
