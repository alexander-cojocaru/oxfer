import { describe, expect, it } from 'vitest';
import { isLog } from './preview';

describe('isLog', () => {
  it('recognises log files and their rotations', () => {
    for (const name of ['app.log', 'APP.LOG', 'app.log.1', 'app.log-20261228', 'catalina.out', 'error_log', 'syslog', 'messages.2'])
      expect(isLog(name), name).toBe(true);
    for (const name of ['notes.txt', 'catalog', 'login.php', 'app.log.gz', 'messages.po', 'output.csv'])
      expect(isLog(name), name).toBe(false);
  });
});
