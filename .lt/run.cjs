const { chromium } = require('playwright')
;(async () => {
  const b = await chromium.launch(); const p = await b.newPage()
  await p.setContent('<html><body></body></html>'); await p.addScriptTag({ path: __dirname + '/out.js' })
  for (const lang of ['js', 'py']) {
    let stale = 0
    for (let k = 0; k < 15; k++) {
      await p.evaluate(l => make(l), lang)
      await p.waitForTimeout(300)
      // delete a bracket in the visible area via real typing
      const pos = await p.evaluate(k => { const t = v.state.doc.toString(); const idx = []; for (let i = 0; i < 2000; i++) if ('([{'.includes(t[i])) idx.push(i); const i = idx[(k * 7) % idx.length]; v.focus(); v.dispatch({ selection: { anchor: i + 1 } }); return i }, k)
      await p.keyboard.press('Backspace')
      await p.waitForTimeout(400)
      const during = await p.evaluate(() => count())
      const ch = await p.evaluate(() => null)
      await p.evaluate(pos => v.dispatch({ selection: { anchor: pos } }), pos)
      const orig = lang === 'py' ? null : null
      // retype the same char
      const c = await p.evaluate(pos => window.__c, pos)
      await p.evaluate(() => v.dispatch({}))
      await p.keyboard.press('Control+z')
      await p.waitForTimeout(600)
      const after = await p.evaluate(() => count())
      if (after > 0) stale++
      if (k < 3) console.log(lang, 'during', during, 'after undo', after)
    }
    console.log(lang, 'stale', stale)
  }
  await b.close()
})()
