// The sample's app with the paths that the conformance suite asks every
// service for (probe/conformance/fixtures/README.md), in a module written as
// the app's own are. The app's modules, pipes and clients are all there.

import type { AddressInfo } from 'node:net';
import { Module } from '@nestjs/common';
import { NestFactory } from '@nestjs/core';
import type { NestExpressApplication } from '@nestjs/platform-express';
import { AppModule } from '../src/app.module.js';
import { configure } from '../src/configure.js';
import { ConformanceModule } from './conformance.module.js';

@Module({ imports: [...(process.env.DATABASE_URL ? [AppModule] : []), ConformanceModule] })
class ConformanceAppModule {}

const app = await NestFactory.create<NestExpressApplication>(ConformanceAppModule, { logger: ['error'] });
app.useBodyParser('text', { type: () => true });
configure(app);
const server = await app.listen(process.env.PORT ?? 0, '127.0.0.1');
console.log(`listening ${(server.address() as AddressInfo).port}`);
