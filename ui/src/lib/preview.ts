/** Whether a file is a log, going by its name (`app.log`, `app.log.1`, `syslog`). */
export function isLog(name: string): boolean {
  return /(\.(log|out|err)|_log)([.-][\d-]+)?$|^(syslog|messages)([.-][\d-]+)?$/i.test(name);
}
