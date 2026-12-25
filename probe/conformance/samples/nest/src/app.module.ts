import { Module } from '@nestjs/common';
import { ConfigModule } from '@nestjs/config';
import { TypeOrmModule } from '@nestjs/typeorm';
import { options } from './data-source.js';
import { HealthModule } from './health/health.module.js';
import { ReturnsModule } from './returns/returns.module.js';

@Module({
  imports: [
    ConfigModule.forRoot({ isGlobal: true, cache: true }),
    TypeOrmModule.forRootAsync({ useFactory: () => options() }),
    ReturnsModule,
    HealthModule,
  ],
})
export class AppModule {}
