import { Mailbox } from './mailbox.mjs';
import { timed } from '../control.mjs';

const publish = timed('claude', 'hook', async () => {
    let input = '';
    for await (const chunk of process.stdin) {
        input += chunk;
        if (Buffer.byteLength(input) > 8 * 1024 * 1024) throw new Error('Claude hook exceeds maximum size');
    }
    new Mailbox().publish(JSON.parse(input));
});
try {
    await publish();
} catch (error) {
    console.error(`Agentix Claude hook: ${error.message}`);
}
