import { HttpModule } from '@nestjs/axios';
import { Module } from '@nestjs/common';
import { ConfigService } from '@nestjs/config';
import { CarrierService } from './carrier.service.js';

@Module({
  imports: [
    HttpModule.registerAsync({
      inject: [ConfigService],
      useFactory: (config: ConfigService) => ({
        baseURL: config.get('CARRIER_URL', 'https://api.parcels.example'),
        headers: { authorization: `Bearer ${config.get('CARRIER_KEY', 'test-key')}` },
        timeout: 5_000,
      }),
    }),
  ],
  providers: [CarrierService],
  exports: [CarrierService],
})
export class CarrierModule {}
