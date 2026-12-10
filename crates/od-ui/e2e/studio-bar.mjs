// The Studio's one bar (#566): in a narrow pane with the tool ⋯ on it,
// History is an item of that ⋯ rather than a button of the bar.
/** Opens or closes History, from the bar or from the tool ⋯. */
export async function toggleHistory(page) {
  const btn = page.getByTestId('history');
  if (await btn.isVisible()) return btn.click();
  await page.getByTestId('tool-more').click();
  await page.getByTestId('tool-history').click();
}
