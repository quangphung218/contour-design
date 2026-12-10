// A Studio project of three files or less opens with its file column closed
// (#566; devices.e2e.mjs checks that). Specs that work in the file column
// start with it open: a project with no stored choice reads "open".
// Use: `await context.addInitScript(filesOpen)` before the first page.
export const filesOpen = () => {
  const get = Storage.prototype.getItem;
  Storage.prototype.getItem = function getItem(key) {
    const value = get.call(this, key);
    return value === null && String(key).startsWith('od.studio.files-open.') ? '1' : value;
  };
};
